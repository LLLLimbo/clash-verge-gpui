use std::{io, net::IpAddr, time::Duration};

use anyhow::{Context as _, Result, ensure};
use hyper::Method;
use ipnet::IpNet;
use serde::Deserialize;
use serde_json::json;
use serde_yaml_ng::{Mapping, to_value};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, NO_ERROR},
    NetworkManagement::{IpHelper::ConvertInterfaceAliasToLuid, Ndis::NET_LUID_LH},
};

use crate::{DnsMode, DnsSettings, TunRouting, TunStack, model::TunConfig, pipe::Pipe};

const DEVICE: &str = "VergeGPUI";

fn entries(input: &str) -> impl Iterator<Item = &str> {
    input
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ';' | ',' | '，' | '；'))
        .filter(|item| !item.is_empty())
}

impl TunRouting {
    pub fn parse(mtu: &str, strict: bool, excluded: &str) -> Result<Self> {
        let mtu = mtu.trim().parse().context("请输入 1280 至 9000 的 MTU 整数")?;
        let mut networks = Vec::new();
        for item in entries(excluded) {
            let prefix: IpNet = item.parse().context("排除网段须为 CIDR，例如 192.168.0.0/16")?;
            if !networks.contains(&prefix) {
                ensure!(networks.len() < 64, "最多可排除 64 个网段");
                networks.push(prefix);
            }
        }
        let routing = Self {
            mtu,
            strict,
            excluded: networks,
        };
        routing.validate()?;
        Ok(routing)
    }

    pub fn addresses(&self) -> String {
        self.excluded
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!((1280..=9000).contains(&self.mtu), "MTU 必须在 1280 至 9000 之间");
        ensure!(self.excluded.len() <= 64, "最多可排除 64 个网段");
        for prefix in &self.excluded {
            ensure!(prefix.prefix_len() > 0, "排除网段不能是默认路由");
            ensure!(*prefix == prefix.trunc(), "请输入网段起始地址，例如 {}", prefix.trunc());
        }
        Ok(())
    }
}

impl DnsSettings {
    pub fn parse(mode: DnsMode, value: &str) -> Result<Self> {
        let mut servers = Vec::new();
        for token in entries(value) {
            let ip: IpAddr = token.parse().context("请输入有效的 DNS 服务器 IP 地址")?;
            if !servers.contains(&ip) {
                servers.push(ip);
            }
        }
        let result = Self { mode, servers };
        result.validate()?;
        Ok(result)
    }

    pub fn addresses(&self) -> String {
        self.servers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!((1..=4).contains(&self.servers.len()), "请指定 1 至 4 个 DNS 服务器");
        ensure!(
            self.servers.iter().all(|ip| !ip.is_unspecified()
                && !ip.is_multicast()
                && !matches!(ip, IpAddr::V4(addr) if addr.is_broadcast())),
            "DNS 服务器地址不可用"
        );
        Ok(())
    }
}

pub(crate) fn prepare(runtime: &mut Mapping, config: &TunConfig) -> Result<()> {
    config.routing.validate()?;
    config.dns.validate()?;
    let servers: Vec<_> = config
        .dns
        .servers
        .iter()
        .map(|ip| match ip {
            IpAddr::V4(addr) => addr.to_string(),
            IpAddr::V6(addr) => format!("[{addr}]:53"),
        })
        .collect();
    runtime.insert(
        "tun".into(),
        to_value(json!({
            "enable": false,
            "device": DEVICE,
            "stack": config.stack,
            "auto-route": true,
            "auto-detect-interface": true,
            "mtu": config.routing.mtu,
            "strict-route": config.routing.strict,
            "route-exclude-address": config.routing.excluded,
            "dns-hijack": ["any:53", "tcp://any:53"]
        }))?,
    );
    runtime.insert(
        "dns".into(),
        to_value(json!({
            "enable": true,
            "listen": "",
            "enhanced-mode": config.dns.mode,
            "fake-ip-range": "198.18.0.1/16",
            "nameserver": servers
        }))?,
    );
    Ok(())
}

pub(crate) fn check_device() -> Result<()> {
    ensure!(!present(DEVICE)?, "{DEVICE} 网卡已存在，请先关闭占用它的程序");
    Ok(())
}

fn present(name: &str) -> Result<bool> {
    let alias: Vec<_> = name.encode_utf16().chain([0]).collect();
    let mut luid = NET_LUID_LH::default();
    // SAFETY: The alias is NUL-terminated and the output points to a live LUID.
    match unsafe { ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut luid) } {
        ERROR_INVALID_PARAMETER | ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND => Ok(false),
        NO_ERROR => Ok(true),
        status => Err(io::Error::from_raw_os_error(status as i32)).context("无法检查 TUN 网卡"),
    }
}

pub(crate) async fn wait_for_device(enabled: bool) -> Result<()> {
    for _ in 0..20 {
        if present(DEVICE)? == enabled {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if enabled {
        anyhow::bail!("Windows 未确认创建 {DEVICE} 网卡")
    }
    anyhow::bail!("{DEVICE} 网卡尚未释放")
}

#[derive(Deserialize)]
struct General {
    tun: Tun,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Tun {
    enable: bool,
    #[serde(default)]
    device: String,
    #[serde(default)]
    stack: String,
    #[serde(default)]
    mtu: u32,
    #[serde(default)]
    strict_route: bool,
    #[serde(default)]
    auto_route: bool,
    #[serde(default)]
    route_exclude_address: Vec<IpNet>,
}

impl Tun {
    pub(crate) fn staged(&self, config: Option<&TunConfig>) -> Result<()> {
        ensure!(!self.enable, "内核启动时 TUN 必须处于关闭状态");
        self.check_config(config)
    }

    fn confirm(&self, expected: Option<&TunConfig>) -> Result<()> {
        ensure!(
            self.enable == expected.is_some(),
            "内核未能切换 TUN，请检查服务权限及虚拟网卡"
        );
        self.check_config(expected)
    }

    pub(crate) async fn confirm_live(&self, expected: Option<&TunConfig>) -> Result<()> {
        self.confirm(expected)?;
        wait_for_device(expected.is_some()).await
    }

    fn check_config(&self, expected: Option<&TunConfig>) -> Result<()> {
        if let Some(config) = expected {
            let name = match config.stack {
                TunStack::Mixed => "mixed",
                TunStack::System => "system",
                TunStack::Gvisor => "gvisor",
            };
            ensure!(
                self.device == DEVICE && self.stack.eq_ignore_ascii_case(name),
                "TUN 网卡或协议栈与设定不一致"
            );
            let routing = &config.routing;
            ensure!(
                self.auto_route
                    && self.mtu == u32::from(routing.mtu)
                    && self.strict_route == routing.strict
                    && self.route_exclude_address.len() == routing.excluded.len()
                    && routing
                        .excluded
                        .iter()
                        .all(|prefix| self.route_exclude_address.contains(prefix)),
                "TUN 路由或 MTU 与设定不一致"
            );
        }
        Ok(())
    }
}

async fn update(pipe: &Pipe, enable: bool) -> Result<Tun> {
    pipe.send(Method::PATCH, "/configs", Some(json!({"tun": {"enable": enable}})))
        .await?;
    Ok(pipe.get::<General>("/configs").await?.tun)
}

pub(crate) async fn set(pipe: &Pipe, config: Option<&TunConfig>) -> Result<()> {
    update(pipe, config.is_some()).await?.confirm_live(config).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_reports_a_missing_adapter_without_an_error() -> Result<()> {
        assert!(!present(&format!("GPUI-{}", uuid::Uuid::new_v4().simple()))?);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires MIHOMO_TEST_BINARY"]
    async fn inactive_tun_configuration_loads_with_every_stack() -> Result<()> {
        use crate::{Options, core::Core, profile::Store};

        let dir = tempfile::tempdir()?;
        let options = Options {
            binary: std::env::var_os("MIHOMO_TEST_BINARY").context("Missing core")?.into(),
            data_dir: dir.path().to_owned(),
        };
        let mut store = Store::default();
        store.network.tun = true;
        for stack in [TunStack::Mixed, TunStack::System, TunStack::Gvisor] {
            store.network.stack = stack;
            if stack == TunStack::Gvisor {
                store.current_mut().dns = DnsSettings::parse(DnsMode::RedirHost, "192.0.2.53;2001:db8::53")?;
                store.network.routing = TunRouting::parse("1400", true, "2001:db8::/32;192.0.2.0/24")?;
            }
            let config = store.compile()?;
            assert_eq!(config.runtime["tun"]["enable"].as_bool(), Some(false));
            assert_eq!(config.runtime["dns"]["listen"].as_str(), Some(""));
            let core = Core::launch(&options, &config.runtime, None).await?;
            let tun = tokio::time::timeout(Duration::from_secs(6), async {
                loop {
                    let tun = core.pipe.get::<General>("/configs").await?.tun;
                    tun.confirm(None)?;
                    if !tun.device.is_empty() {
                        break anyhow::Ok(tun);
                    }
                    tokio::time::sleep(Duration::from_millis(75)).await;
                }
            })
            .await
            .context("Timed out waiting for the inactive TUN configuration")??;
            tun.staged(config.tun.as_ref())?;
            assert_eq!(tun.device, DEVICE);
            assert_eq!(tun.stack.to_lowercase(), format!("{stack:?}").to_lowercase());
            update(&core.pipe, false).await?.staged(config.tun.as_ref())?;
            core.stop().await?;
        }
        Ok(())
    }

    #[test]
    fn dns_servers_are_bounded_numeric_addresses() -> Result<()> {
        let mode = DnsMode::FakeIp;
        let dns = DnsSettings::parse(mode, "192.0.2.53; 192.0.2.53；2001:db8::53")?;
        assert_eq!(dns.addresses(), "192.0.2.53; 2001:db8::53");
        for invalid in [
            "",
            "0.0.0.0",
            "ff02::1",
            "https://dns.invalid",
            "1.1.1.1;2.2.2.2;3.3.3.3;4.4.4.4;5.5.5.5",
        ] {
            assert!(DnsSettings::parse(mode, invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn routes_require_network_prefixes_and_a_supported_mtu() -> Result<()> {
        let routing = TunRouting::parse(" 1400 ", false, "192.0.2.0/24；2001:db8::/32 192.0.2.0/24")?;
        assert_eq!(routing.addresses(), "192.0.2.0/24; 2001:db8::/32");
        for invalid in ["192.0.2.17/24", "0.0.0.0/0", "::/0", "192.0.2.1", "example.org"] {
            assert!(TunRouting::parse("1500", true, invalid).is_err());
        }
        for invalid in ["1279", "9001", "1.5", ""] {
            assert!(TunRouting::parse(invalid, false, "").is_err());
        }
        Ok(())
    }

    #[test]
    fn verifies_the_live_device_and_stack_after_a_patch() -> Result<()> {
        let config = TunConfig {
            stack: TunStack::Gvisor,
            ..Default::default()
        };
        let mixed = TunConfig::default();
        let mut tun = Tun {
            device: DEVICE.into(),
            stack: "gVisor".into(),
            mtu: 1500,
            auto_route: true,
            ..Default::default()
        };
        tun.confirm(None)?;
        tun.staged(Some(&config))?;
        assert!(tun.staged(Some(&mixed)).is_err());
        assert!(tun.confirm(Some(&config)).is_err());
        tun.enable = true;
        assert!(tun.staged(Some(&config)).is_err());
        tun.confirm(Some(&config))?;
        assert!(tun.confirm(Some(&mixed)).is_err());
        tun.strict_route = true;
        assert!(tun.confirm(Some(&config)).is_err());
        tun.strict_route = false;
        tun.device = "Other".into();
        assert!(tun.confirm(Some(&config)).is_err());
        assert!(tun.confirm(None).is_err());
        Ok(())
    }
}
