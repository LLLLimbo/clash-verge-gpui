use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{StreamExt as _, stream};
use percent_encoding::percent_decode_str;
use reqwest::{Client, Proxy, Url, redirect::Policy};
use tokio::{runtime::Handle, sync::mpsc};

use crate::{ServiceStatus, Snapshot, Status};

const MAX_BYTES: usize = 512 * 1024;
const MAX_GROUPS: usize = 128;

pub(crate) fn load(runtime: &Handle, state: &Snapshot) -> mpsc::Receiver<(String, Vec<u8>)> {
    let (sender, receiver) = mpsc::channel(4);
    let Some(view) = state
        .view
        .as_ref()
        .filter(|_| state.layout.group_icons && state.status == Status::Running)
    else {
        return receiver;
    };
    let sources = view
        .groups
        .iter()
        .chain(view.global.iter())
        .filter_map(|group| {
            let value = group.icon.as_deref()?.trim();
            (!value.is_empty() && value.len() <= 2 * MAX_BYTES).then(|| (group.name.to_string(), value.to_owned()))
        })
        .take(MAX_GROUPS)
        .collect::<Vec<_>>();
    let port = state.mixed_port;
    let remote = port != 0 && state.network.service != ServiceStatus::Isolated;
    runtime.spawn(async move {
        let http = if remote && sources.iter().any(|(_, s)| s.starts_with("https://")) {
            client(port)
        } else {
            None
        };
        let mut jobs = stream::iter(sources)
            .map(|(name, source)| {
                let http = http.as_ref();
                async move {
                    let data = if source.starts_with("https://") {
                        download(http?, &source).await?
                    } else {
                        inline(&source)?
                    };
                    Some((name, data))
                }
            })
            .buffer_unordered(4);
        loop {
            tokio::select! {
                ()=sender.closed()=>break,
                next=jobs.next()=>match next{
                    Some(Some(result))=>if sender.send(result).await.is_err(){break;},
                    Some(None)=>{},
                    None=>break,
                }
            }
        }
    });
    receiver
}

fn client(port: u16) -> Option<Client> {
    Client::builder()
        .proxy(Proxy::all(format!("http://127.0.0.1:{port}")).ok()?)
        .timeout(Duration::from_secs(8))
        .redirect(Policy::none())
        .https_only(true)
        .build()
        .ok()
}

async fn download(client: &Client, source: &str) -> Option<Vec<u8>> {
    let url = Url::parse(source).ok()?;
    let host = url.domain()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !host.contains('.')
        || host.ends_with(".local")
        || host.ends_with(".localhost")
    {
        return None;
    }
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() || response.content_length().is_some_and(|len| len > MAX_BYTES as u64) {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_BYTES - data.len() {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

fn inline(source: &str) -> Option<Vec<u8>> {
    let bytes = if source.starts_with("<svg") {
        source.as_bytes().to_vec()
    } else {
        let (kind, data) = source.strip_prefix("data:image/")?.split_once(',')?;
        let bytes = percent_decode_str(data).collect::<Vec<_>>();
        if kind.ends_with(";base64") {
            STANDARD.decode(bytes).ok()?
        } else {
            bytes
        }
    };
    (!bytes.is_empty() && bytes.len() <= MAX_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_inline_images_and_ignores_non_image_paths() {
        assert_eq!(
            inline("data:image/svg+xml;charset=utf-8,%3Csvg%2F%3E"),
            Some(b"<svg/>".to_vec())
        );
        assert_eq!(inline("data:image/svg+xml;base64,PHN2Zy8+"), Some(b"<svg/>".to_vec()));
        assert!(inline("data:application/octet-stream,payload").is_none());
        assert!(inline("file:///logo.svg").is_none());
        assert!(inline(&format!("<svg>{}", " ".repeat(MAX_BYTES))).is_none());
    }
}
