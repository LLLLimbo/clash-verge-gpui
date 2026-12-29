use std::{io, ptr, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_yaml_ng::Mapping;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions},
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
};

use crate::{
    core::Core,
    model::TunConfig,
    pipe::{MAX_RESPONSE, Pipe},
};

pub(super) const CONTROL: &str = r"\\.\pipe\clash-verge-gpui-service-v1";
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(super) const MAX_START: usize = 16 * 1024 * 1024;
pub(super) const MAX_CALL: usize = 64 * 1024;
pub(super) const TIMEOUT: Duration = Duration::from_secs(6);

pub(super) fn listen(name: &str, owner: &str, first: bool) -> Result<NamedPipeServer> {
    ensure!(
        owner.starts_with("S-1-") && owner[4..].chars().all(|ch| ch.is_ascii_digit() || ch == '-'),
        "无效的用户 SID"
    );
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{owner})");
    let encoded: Vec<_> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: The local descriptor is valid for the synchronous pipe creation and freed exactly once.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            encoded.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error()).context("无法创建服务管道权限");
        }
        let mut security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, ptr::from_mut(&mut security).cast());
        LocalFree(descriptor);
        Ok(result?)
    }
}

pub(super) async fn write_frame(out: &mut (impl AsyncWrite + Unpin), data: &[u8], max: usize) -> Result<()> {
    ensure!(data.len() <= max, "服务消息超出大小限制");
    out.write_u32(data.len().try_into()?).await?;
    out.write_all(data).await?;
    Ok(())
}

pub(super) async fn read_frame(input: &mut (impl AsyncRead + Unpin), max: usize) -> Result<Vec<u8>> {
    let size = input.read_u32().await? as usize;
    ensure!(size <= max, "服务消息超出大小限制");
    let mut data = vec![0; size];
    input.read_exact(&mut data).await?;
    Ok(data)
}

pub(super) async fn read_json<T: DeserializeOwned>(client: &mut NamedPipeServer, max: usize) -> Result<T> {
    let data = zeroize::Zeroizing::new(read_frame(client, max).await?);
    Ok(serde_json::from_slice(&data)?)
}

pub(super) async fn respond(out: &mut NamedPipeServer, result: Result<Bytes>) -> Result<()> {
    match result {
        Ok(data) => {
            out.write_u8(0).await?;
            write_frame(out, &data, MAX_RESPONSE).await
        }
        Err(error) => {
            out.write_u8(1).await?;
            let message: String = format!("{error:#}").chars().take(1024).collect();
            write_frame(out, message.as_bytes(), MAX_CALL).await
        }
    }
}

pub(super) async fn response(client: &mut NamedPipeClient) -> Result<Bytes> {
    match client.read_u8().await? {
        0 => Ok(Bytes::from(read_frame(client, MAX_RESPONSE).await?)),
        1 => bail!("{}", String::from_utf8_lossy(&read_frame(client, MAX_CALL).await?)),
        _ => bail!("独立服务响应无效"),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    pub(super) runtime: Mapping,
    pub(super) port: u16,
    pub(super) lan: Option<crate::LanInterface>,
    pub(super) tun: Option<TunConfig>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Ready {
    pub(super) endpoint: String,
    pub(super) version: String,
}

pub(crate) struct Lease(NamedPipeClient);

impl Lease {
    pub(crate) fn check(&self) -> Result<()> {
        match self.0.try_read(&mut [0]) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            _ => bail!("独立服务或托管内核已断开"),
        }
    }

    pub(crate) async fn stop(mut self) -> Result<()> {
        timeout(Duration::from_secs(16), async {
            self.0.write_u8(1).await?;
            response(&mut self.0).await
        })
        .await
        .context("等待服务释放内核超时")??;
        Ok(())
    }
}

pub(super) async fn connect(name: &str, pid: u32, request: Launch) -> Result<Core> {
    let mut control = Pipe::new(name.into(), pid, true).connect().await?;
    let version = timeout(TIMEOUT, read_frame(&mut control, MAX_CALL)).await??;
    ensure!(version == VERSION.as_bytes(), "服务版本不匹配，请修复服务");
    let data = zeroize::Zeroizing::new(serde_json::to_vec(&request)?);
    timeout(TIMEOUT, write_frame(&mut control, &data, MAX_START)).await??;
    let ready: Ready = serde_json::from_slice(&timeout(Duration::from_secs(24), response(&mut control)).await??)?;
    ensure!(
        ready.endpoint.starts_with(r"\\.\pipe\clash-verge-gpui-"),
        "无效的服务端点"
    );
    Ok(Core::hosted(
        Pipe::new(ready.endpoint, pid, true),
        ready.version,
        Lease(control),
    ))
}
