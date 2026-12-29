use std::{
    net::{Ipv4Addr, Ipv6Addr},
    time::Duration,
};

use anyhow::Result;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use uuid::Uuid;

pub(super) struct Pac {
    pub(super) url: String,
    server: JoinSet<()>,
}

impl Pac {
    pub(super) async fn start(port: u16, bypass: &str) -> Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let path = format!("/{}.pac", Uuid::new_v4().simple());
        let url = format!("http://{}{path}", socket.local_addr()?);
        let body = script(port, bypass)?;
        let mut server = JoinSet::new();
        server.spawn(async move {
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = socket.accept(), if clients.len() < 16 => {
                        let Ok((stream, _)) = accepted else { break };
                        let path = path.clone();
                        let body = body.clone();
                        clients.spawn(async move {
                            let _ = timeout(Duration::from_secs(3), serve(stream, &path, &body)).await;
                        });
                    }
                    _ = clients.join_next(), if !clients.is_empty() => {}
                }
            }
        });
        Ok(Self { url, server })
    }

    pub(super) fn running(&mut self) -> bool {
        self.server.try_join_next().is_none() && !self.server.is_empty()
    }
}

fn script(port: u16, bypass: &str) -> Result<String> {
    let mut patterns = Vec::new();
    for pattern in bypass.split(';').filter(|pattern| !pattern.is_empty()) {
        patterns.push(pattern);
        if let Some(host) = pattern.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && host.parse::<Ipv6Addr>().is_ok()
        {
            patterns.push(host);
        }
    }
    let escaped = serde_json::to_string(&patterns)?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(format!(
        r#"function FindProxyForURL(url, host) {{
  var patterns = {escaped};
  host = host.toLowerCase();
  for (var i = 0; i < patterns.length; i++) {{
    var pattern = patterns[i].toLowerCase();
    if (pattern === "<local>" ? host.indexOf(":") < 0 && isPlainHostName(host) : shExpMatch(host, pattern)) return "DIRECT";
  }}
  return "PROXY 127.0.0.1:{port}";
}}"#
    ))
}

async fn serve(mut socket: TcpStream, path: &str, body: &str) -> Result<()> {
    let mut bytes = [0u8; 8192];
    let mut used = 0;
    while !bytes[..used].windows(4).any(|s| s == b"\r\n\r\n") {
        let read = socket.read(&mut bytes[used..]).await?;
        if read == 0 {
            return Ok(());
        }
        used += read;
    }
    let request = std::str::from_utf8(&bytes[..used])?.lines().next().unwrap_or_default();
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default();
    if !matches!(method, "GET" | "HEAD") || parts.next() != Some(path) {
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(headers.as_bytes()).await?;
    if method == "GET" {
        socket.write_all(body.as_bytes()).await?;
    }
    socket.shutdown().await?;
    Ok(())
}
