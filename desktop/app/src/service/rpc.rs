use anyhow::{Result, bail, ensure};
use futures::{StreamExt as _, stream};
use hyper::{Method, Uri, body::Bytes};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::AsyncReadExt as _,
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer},
    time::timeout,
};

use super::ipc::{MAX_CALL, TIMEOUT, read_json, respond, response, write_frame};
use crate::{
    Mode, network,
    pipe::{Frames, Pipe, encode},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    method: String,
    path: String,
    payload: Option<Value>,
}

impl Call {
    async fn send(&self, client: &mut NamedPipeClient) -> Result<Bytes> {
        write_frame(client, &serde_json::to_vec(self)?, MAX_CALL).await?;
        response(client).await
    }
}

pub(crate) async fn request(mut client: NamedPipeClient, method: Method, path: &str, payload: Bytes) -> Result<Bytes> {
    let payload = if payload.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&payload)?)
    };
    Call {
        method: method.to_string(),
        path: path.to_owned(),
        payload,
    }
    .send(&mut client)
    .await
}

pub(crate) async fn subscribe(mut client: NamedPipeClient, path: &str) -> Result<Frames> {
    Call {
        method: "STREAM".into(),
        path: path.into(),
        payload: None,
    }
    .send(&mut client)
    .await?;
    Ok(stream::try_unfold(client, |mut client| async move {
        let frame = response(&mut client).await?;
        Ok(Some((frame, client)))
    })
    .boxed())
}

fn segment(value: &str) -> bool {
    if matches!(value, "" | "." | "..") {
        return false;
    }
    percent_decode_str(value)
        .decode_utf8()
        .is_ok_and(|decoded| !decoded.chars().any(char::is_control) && encode(&decoded).to_string() == value)
}

fn delay_path(path: &str) -> bool {
    let Some((path, query)) = path.split_once("?url=") else {
        return false;
    };
    let Some(encoded) = query.strip_suffix("&timeout=4000") else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    let valid = match parts.as_slice() {
        ["", "providers", "proxies", provider, node, "healthcheck"] => segment(provider) && segment(node),
        ["", "proxies", node, "delay"] => segment(node),
        _ => false,
    };
    valid
        && segment(encoded)
        && percent_decode_str(encoded).decode_utf8().is_ok_and(|url| {
            url.parse::<Uri>()
                .is_ok_and(|uri| matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some())
        })
}

fn permitted(call: &Call, tun: bool) -> Result<Method> {
    let path = call.path.as_str();
    let node = path.strip_prefix("/proxies/").is_some_and(segment);
    match (call.method.as_str(), &call.payload) {
        ("GET", None)
            if matches!(
                path,
                "/configs" | "/proxies" | "/providers/proxies" | "/group" | "/rules" | "/connections"
            ) || delay_path(path) =>
        {
            Ok(Method::GET)
        }
        ("DELETE", None)
            if node || path == "/connections" || path.strip_prefix("/connections/").is_some_and(segment) =>
        {
            Ok(Method::DELETE)
        }
        ("PUT", Some(value))
            if node && value.get("name").is_some_and(Value::is_string) && *value == json!({"name": value["name"]}) =>
        {
            Ok(Method::PUT)
        }
        ("PATCH", Some(value)) if path == "/configs" => {
            if let Some(mode) = value.get("mode") {
                let mode: Mode = serde_json::from_value(mode.clone())?;
                ensure!(*value == json!({"mode": mode}), "只允许修改代理模式");
            } else {
                ensure!(tun, "当前服务会话未授权 TUN");
                let enabled = value["tun"]["enable"]
                    .as_bool()
                    .ok_or_else(|| anyhow::anyhow!("无效的 TUN 状态"))?;
                ensure!(*value == json!({"tun": {"enable": enabled}}), "只允许切换 TUN");
                if enabled {
                    network::check_clients()?;
                    network::tun::check_device()?;
                }
            }
            Ok(Method::PATCH)
        }
        _ => bail!("独立服务不支持该操作"),
    }
}

async fn execute(pipe: &Pipe, call: Call, tun: bool) -> Result<Bytes> {
    let method = permitted(&call, tun)?;
    let data = call
        .payload
        .map(|value| serde_json::to_vec(&value))
        .transpose()?
        .unwrap_or_default();
    timeout(TIMEOUT, pipe.local_request(method, &call.path, Bytes::from(data))).await?
}

async fn stream_to(client: &mut NamedPipeServer, pipe: &Pipe, call: &Call) -> Result<()> {
    let allowed = matches!(
        call.path.as_str(),
        "/traffic" | "/memory" | "/connections?interval=500" | "/logs?level=debug"
    );
    ensure!(allowed && call.payload.is_none(), "独立服务不支持该数据流");
    let mut stream = pipe.local_subscribe(&call.path).await?;
    respond(client, Ok(Bytes::new())).await?;
    loop {
        tokio::select! {
            _ = client.read_u8() => return Ok(()),
            frame = stream.next() => {
                let Some(frame) = frame else { return Ok(()) };
                timeout(TIMEOUT, respond(client, frame)).await??;
            }
        }
    }
}

pub(super) async fn handle(mut client: NamedPipeServer, pipe: Pipe, tun: bool) -> Result<()> {
    let call: Call = timeout(TIMEOUT, read_json(&mut client, MAX_CALL)).await??;
    let result = if call.method == "STREAM" {
        match stream_to(&mut client, &pipe, &call).await {
            Ok(()) => return Ok(()),
            Err(error) => Err(error),
        }
    } else {
        execute(&pipe, call, tun).await
    };
    timeout(TIMEOUT, respond(&mut client, result)).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_only_accepts_typed_runtime_changes() {
        let allowed = |method: &str, path: &str, payload| {
            permitted(
                &Call {
                    method: method.into(),
                    path: path.into(),
                    payload,
                },
                false,
            )
            .is_ok()
        };
        assert!(allowed("PATCH", "/configs", Some(json!({"mode": "direct"}))));
        assert!(allowed(
            "GET",
            "/proxies/a%20b/delay?url=https%3A%2F%2Fexample.invalid&timeout=4000",
            None
        ));
        assert!(allowed("PUT", "/proxies/%E4%B8%AD", Some(json!({"name":"DIRECT"}))));
        assert!(!allowed(
            "PATCH",
            "/configs",
            Some(json!({"mode":"direct","allow-lan":true}))
        ));
        assert!(!allowed("PATCH", "/configs", Some(json!({"tun":{"enable":true}}))));
        assert!(!allowed("PUT", "/configs", None));
        assert!(!allowed("POST", "/upgrade", None));
        assert!(!allowed("DELETE", "/connections/../configs", None));
        assert!(!allowed(
            "GET",
            "/proxies/test/delay?url=file%3A%2F%2F%2Fexample&timeout=4000",
            None
        ));
    }
}
