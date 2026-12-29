use std::time::Duration;

use anyhow::{Result, ensure};
use hyper::body::Bytes;
use serde_yaml_ng::Value;
use tokio::{
    io::AsyncReadExt as _,
    net::windows::named_pipe::NamedPipeServer,
    sync::oneshot,
    task::JoinSet,
    time::{interval, timeout},
};

use super::{
    ipc::{Launch, MAX_CALL, MAX_START, Ready, TIMEOUT, VERSION, listen, read_json, respond, write_frame},
    rpc,
};
use crate::{Options, core::Core, network, pipe::Pipe, profile};

pub(crate) struct Broker {
    control: String,
    owner: String,
    options: Options,
    allow_network: bool,
    next: NamedPipeServer,
}

fn validate_nested(value: &Value) -> Result<()> {
    match value {
        Value::Mapping(map) => {
            for (key, item) in map {
                let key = key
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("服务模式要求配置键为字符串"))?;
                ensure!(
                    !matches!(
                        key.to_ascii_lowercase().as_str(),
                        "certificate"
                            | "private-key"
                            | "ca"
                            | "ca-str"
                            | "client-cert"
                            | "client-key"
                            | "config-path"
                            | "external-controller"
                            | "external-controller-pipe"
                            | "external-controller-unix"
                    ),
                    "服务模式不支持配置项 {key}"
                );
                validate_nested(item)?;
            }
        }
        Value::Sequence(list) => {
            for item in list {
                validate_nested(item)?;
            }
        }
        Value::Tagged(_) => anyhow::bail!("服务模式不支持 YAML 标签"),
        _ => {}
    }
    Ok(())
}

impl Launch {
    fn prepare(&mut self, allow_network: bool) -> Result<()> {
        ensure!(allow_network || self.tun.is_none(), "未授权 TUN");
        if let Some(lan) = &self.lan {
            ensure!(allow_network, "未授权局域网连接");
            lan.ensure_available(&network::lan::interfaces()?)?;
        }
        profile::prepare(&mut self.runtime, self.port, self.lan.as_ref(), self.tun.as_ref())?;
        for key in ["proxies", "proxy-providers", "proxy-groups"] {
            if let Some(value) = self.runtime.get(key) {
                validate_nested(value)?;
            }
        }
        Ok(())
    }
}

impl Broker {
    pub(crate) fn new(control: String, owner: String, options: Options, allow_network: bool) -> Result<Self> {
        let options = crate::assets::prepare(options, true)?;
        let next = listen(&control, &owner, true)?;
        Ok(Self {
            control,
            owner,
            options,
            allow_network,
            next,
        })
    }

    pub(crate) async fn serve(mut self, mut stop: oneshot::Receiver<()>) -> Result<()> {
        loop {
            tokio::select! {
                _ = &mut stop => return Ok(()),
                connected = self.next.connect() => connected?,
            }
            let next = listen(&self.control, &self.owner, false)?;
            let mut client = std::mem::replace(&mut self.next, next);
            let result = self.session(&mut client, &mut stop).await;
            let exit = matches!(result, Ok(true)) || stop.is_terminated();
            let _ = timeout(TIMEOUT, respond(&mut client, result.map(|_| Bytes::new()))).await;
            if exit {
                return Ok(());
            }
        }
    }

    async fn launch(&self, client: &mut NamedPipeServer) -> Result<(Core, bool)> {
        write_frame(client, VERSION.as_bytes(), MAX_CALL).await?;
        let mut request: Launch = timeout(TIMEOUT, read_json(client, MAX_START)).await??;
        request.prepare(self.allow_network)?;
        let endpoint = request.lan.as_ref().map(|lan| lan.endpoint(request.port));
        let core = Core::launch(&self.options, &request.runtime, endpoint).await?;
        Ok((core, request.tun.is_some()))
    }

    async fn session(&self, client: &mut NamedPipeServer, stop: &mut oneshot::Receiver<()>) -> Result<bool> {
        let (core, tun) = tokio::select! {
            _ = &mut *stop => return Ok(true),
            result = self.launch(client) => result?,
        };
        let endpoint = Pipe::unique_name();
        let mut next = listen(&endpoint, &self.owner, true)?;
        let ready = Ready {
            endpoint,
            version: core.version.clone(),
        };
        respond(client, Ok(Bytes::from(serde_json::to_vec(&ready)?))).await?;
        let mut tasks = JoinSet::new();
        let mut health = interval(Duration::from_millis(500));
        let mut engine = core;
        let result = loop {
            tokio::select! {
                _ = &mut *stop => break Ok(true),
                _ = client.read_u8() => break Ok(false),
                _ = health.tick() => if let Err(error) = engine.check() { break Err(error); },
                _ = tasks.join_next(), if !tasks.is_empty() => {}
                connected = next.connect(), if tasks.len() < 32 => {
                    if let Err(error) = connected { break Err(error.into()); }
                    let incoming = next;
                    next = match listen(&ready.endpoint, &self.owner, false) {
                        Ok(server) => server,
                        Err(error) => break Err(error),
                    };
                    tasks.spawn(rpc::handle(incoming, engine.pipe.clone(), tun));
                }
            }
        };
        tasks.shutdown().await;
        if tun {
            let _ = network::tun::set(&engine.pipe, None).await;
        }
        engine.stop().await?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{core::user_sid, profile::Store};
    use anyhow::Context as _;
    use futures::StreamExt as _;
    use hyper::Method;
    use serde_json::{Value as Json, json};
    use serde_yaml_ng::Mapping;

    #[tokio::test]
    #[ignore = "requires MIHOMO_TEST_BINARY"]
    async fn isolated_broker_transports_api_and_reaps_disconnected_cores() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let options = Options {
            binary: std::env::var_os("MIHOMO_TEST_BINARY").context("Missing core")?.into(),
            data_dir: dir.path().to_owned(),
        };
        crate::assets::verify_core(&options.binary)?;
        let control = Pipe::unique_name();
        let server = Broker::new(control.clone(), user_sid()?, options, false)?;
        let (shutdown, stop) = oneshot::channel();
        let broker = tokio::spawn(server.serve(stop));
        let pid = std::process::id();
        let start = || -> Result<Launch> {
            Ok(Launch {
                runtime: Store::default().compile()?.runtime,
                port: 0,
                lan: None,
                tun: None,
            })
        };
        ensure!(
            Pipe::new(control.clone(), pid.wrapping_add(1), true)
                .connect()
                .await
                .is_err()
        );
        let mut denied = start()?;
        denied.tun = Some(crate::model::TunConfig::default());
        ensure!(super::super::ipc::connect(&control, pid, denied).await.is_err());
        let mut geo = start()?;
        geo.runtime.insert(
            "rules".into(),
            serde_yaml_ng::to_value(["GEOIP,CN,DIRECT,no-resolve", "MATCH,DIRECT"])?,
        );
        let mut core = super::super::ipc::connect(&control, pid, geo).await?;
        core.check()?;
        let config = core.pipe.get::<Json>("/configs").await?;
        ensure!(config["mixed-port"] == 0 && config["tun"]["enable"] == false);
        let rules = core.pipe.get::<Json>("/rules").await?;
        let geoip = &rules["rules"][0];
        ensure!(geoip["type"] == "GeoIP" && geoip["payload"] == "cn");
        let mut traffic = core.pipe.subscribe("/traffic").await?;
        let first = timeout(TIMEOUT, traffic.next()).await?.context("No traffic")??;
        ensure!(serde_json::from_slice::<Json>(&first)?.get("up").is_some());
        core.pipe.select("默认策略", Some("REJECT")).await?;
        let proxies = core.pipe.get::<Json>("/proxies").await?;
        ensure!(proxies["proxies"]["默认策略"]["now"] == "REJECT");
        core.pipe
            .send(Method::PATCH, "/configs", Some(json!({"mode":"global"})))
            .await?;
        ensure!(core.pipe.get::<Json>("/configs").await?["mode"] == "global");
        ensure!(core.pipe.get::<Json>("/version").await.is_err());
        core.stop().await?;
        drop(traffic);
        let core = super::super::ipc::connect(&control, pid, start()?).await?;
        let stale = core.pipe.clone();
        drop(core);
        let next = super::super::ipc::connect(&control, pid, start()?).await?;
        ensure!(stale.get::<Json>("/configs").await.is_err());
        let _ = shutdown.send(());
        timeout(TIMEOUT, broker).await???;
        ensure!(next.pipe.get::<Json>("/configs").await.is_err());
        Ok(())
    }

    #[test]
    fn host_owns_all_listeners_and_paths() -> Result<()> {
        let mut request = Launch {
            port: 0,
            lan: None,
            tun: None,
            runtime: serde_yaml_ng::from_str(
                "rules: [MATCH]\nexternal-controller: '0.0.0.0:7777'\nallow-lan: true\ntun: {enable: true}\ndns: {listen: ':53'}\nlisteners: []\n",
            )?,
        };
        request.prepare(false)?;
        assert_eq!(request.runtime["allow-lan"], Value::Bool(false));
        assert_eq!(request.runtime["external-controller"], Value::String(String::new()));
        for key in ["listeners", "dns", "tun"] {
            assert!(!request.runtime.contains_key(key));
        }
        request.port = 17897;
        request.lan = Some(crate::LanInterface {
            name: "Unknown".into(),
            address: "0.0.0.0/0".parse()?,
            luid: 0,
        });
        assert!(request.prepare(false).is_err());
        assert!(request.prepare(true).is_err());
        request.lan = None;
        request.tun = Some(crate::model::TunConfig::default());
        assert!(request.prepare(false).is_err());
        request.prepare(true)?;
        assert_eq!(request.runtime["tun"]["enable"], Value::Bool(false));
        request.runtime = serde_yaml_ng::from_str::<Mapping>("proxies: [{type: http, certificate: secret.pem}]")?;
        assert!(request.prepare(true).is_err());
        Ok(())
    }
}
