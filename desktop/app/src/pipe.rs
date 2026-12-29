use std::{io, num::NonZeroUsize, os::windows::io::AsRawHandle as _, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use clash_verge_task::retry::{RetryError, RetryPolicy, retry};
use futures::{
    StreamExt as _,
    stream::{self, BoxStream},
};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::{
    Method, Request,
    body::Bytes,
    client::conn::http1,
    header::{CONTENT_TYPE, HOST},
};
use hyper_util::rt::TokioIo;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{
    net::windows::named_pipe::{ClientOptions, NamedPipeClient},
    task::JoinSet,
    time::timeout,
};
use tokio_tungstenite::{client_async, tungstenite::Message};
use uuid::Uuid;
use windows_sys::Win32::{Foundation::ERROR_PIPE_BUSY, System::Pipes::GetNamedPipeServerProcessId};

use crate::service;

const TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const MAX_RESPONSE: usize = 32 * 1024 * 1024;
pub(crate) type Frames = BoxStream<'static, Result<Bytes>>;
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub(crate) fn encode(value: &str) -> impl std::fmt::Display + '_ {
    utf8_percent_encode(value, PATH_SEGMENT)
}

#[derive(Clone)]
pub(crate) struct Pipe {
    name: String,
    pid: u32,
    hosted: bool,
}

impl Pipe {
    pub(crate) fn unique_name() -> String {
        format!(r"\\.\pipe\clash-verge-gpui-{}", Uuid::new_v4())
    }

    pub(crate) const fn new(name: String, pid: u32, hosted: bool) -> Self {
        Self { name, pid, hosted }
    }

    pub(crate) async fn connect(&self) -> Result<NamedPipeClient> {
        let policy = RetryPolicy::fixed(
            NonZeroUsize::new(50).expect("positive attempts"),
            Duration::from_millis(10),
        );
        let client = retry(policy, |_| {
            std::future::ready(ClientOptions::new().open(&self.name).map_err(|error| {
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
                    RetryError::Retry(error)
                } else {
                    RetryError::Stop(error)
                }
            }))
        })
        .await?;
        let mut pid = 0;
        // SAFETY: The client owns the live pipe handle and pid is a valid DWORD output.
        if unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error()).context("无法确认管道进程");
        }
        ensure!(pid == self.pid, "管道进程与预期不符");
        Ok(client)
    }

    async fn request(&self, method: Method, path: &str, payload: Bytes) -> Result<Bytes> {
        if self.hosted {
            return service::request(self.connect().await?, method, path, payload).await;
        }
        self.local_request(method, path, payload).await
    }

    pub(crate) async fn local_request(&self, method: Method, path: &str, payload: Bytes) -> Result<Bytes> {
        let stream = self.connect().await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let mut driver = JoinSet::new();
        driver.spawn(connection);
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "localhost")
            .header(CONTENT_TYPE, "application/json")
            .body(Full::new(payload))?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_RESPONSE)
            .collect()
            .await
            .map_err(anyhow::Error::from_boxed)?
            .to_bytes();
        if !status.is_success() {
            let detail = serde_json::from_slice::<Value>(&body).ok();
            let message = detail
                .as_ref()
                .and_then(|v| v.get("message"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            bail!("Mihomo {status} {message}");
        }
        Ok(body)
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let body = timeout(TIMEOUT, self.request(Method::GET, path, Bytes::new())).await??;
        serde_json::from_slice(&body).with_context(|| format!("Invalid response for {path}"))
    }

    pub(crate) async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<()> {
        let payload = body
            .map(|value| serde_json::to_vec(&value))
            .transpose()?
            .unwrap_or_default();
        timeout(TIMEOUT, self.request(method, path, Bytes::from(payload))).await??;
        Ok(())
    }

    pub(crate) async fn select(&self, group: &str, node: Option<&str>) -> Result<()> {
        let path = format!("/proxies/{}", encode(group));
        match node {
            Some(name) => self.send(Method::PUT, &path, Some(json!({"name": name}))).await,
            None => self.send(Method::DELETE, &path, None).await,
        }
    }

    pub(crate) async fn close_connection(&self, id: Option<&str>) -> Result<()> {
        let path = id.map_or_else(
            || "/connections".to_owned(),
            |id| format!("/connections/{}", encode(id)),
        );
        self.send(Method::DELETE, &path, None).await
    }

    pub(crate) async fn subscribe(&self, path: &str) -> Result<Frames> {
        if self.hosted {
            return timeout(TIMEOUT, service::subscribe(self.connect().await?, path)).await?;
        }
        self.local_subscribe(path).await
    }

    pub(crate) async fn local_subscribe(&self, path: &str) -> Result<Frames> {
        let client = self.connect().await?;
        let (socket, _) = timeout(TIMEOUT, client_async(format!("ws://localhost{path}"), client)).await??;
        Ok(stream::try_unfold(socket, |mut socket| async move {
            loop {
                let bytes = match socket.next().await {
                    Some(Ok(Message::Text(text))) => text.into(),
                    Some(Ok(Message::Binary(bytes))) => bytes,
                    Some(Err(error)) => return Err(error.into()),
                    None | Some(Ok(Message::Close(_))) => return Ok(None),
                    _ => continue,
                };
                return Ok(Some((bytes, socket)));
            }
        })
        .boxed())
    }
}
