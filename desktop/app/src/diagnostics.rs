use std::{net::IpAddr, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};
use clash_verge_media_unlock::{UnlockItem, check_media_unlock_item, default_unlock_items};
use futures::{
    StreamExt as _,
    stream::{self, BoxStream},
};
use reqwest::{Client, Proxy};
use serde::Deserialize;
use tokio::time::Instant;

pub const SITES: [(&str, &str); 4] = [
    ("Apple", "https://www.apple.com"),
    ("GitHub", "https://github.com"),
    ("Google", "https://www.google.com"),
    ("YouTube", "https://www.youtube.com"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Check {
    Media(Option<usize>),
    Sites(Option<usize>),
    Ip,
}

#[derive(Clone, Deserialize)]
pub struct IpInfo {
    pub ip: IpAddr,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub organization: String,
}

#[derive(Clone)]
pub struct Diagnostics {
    pub media: Vec<UnlockItem>,
    pub sites: [Option<u64>; SITES.len()],
    pub ip: Option<IpInfo>,
    pub ip_failed: bool,
    pub running: Option<Check>,
}

impl Default for Diagnostics {
    fn default() -> Self {
        let mut media = default_unlock_items();
        media.sort_by_cached_key(|item| item.name.to_lowercase());
        Self {
            media,
            sites: [None; SITES.len()],
            ip: None,
            ip_failed: false,
            running: None,
        }
    }
}

pub(crate) enum Outcome {
    Media(usize, UnlockItem),
    Site(usize, u64),
    Ip(Option<IpInfo>),
}

#[derive(Default)]
pub(crate) struct Checks {
    pending: Option<BoxStream<'static, Outcome>>,
}

impl Checks {
    pub(crate) fn start(&mut self, port: u16, check: Check, state: &mut Arc<Diagnostics>) -> Result<()> {
        ensure!(self.pending.is_none(), "测试正在进行");
        ensure!(port != 0, "请先在设置中开启混合代理端口");
        let client = Client::builder()
            .proxy(Proxy::all(format!("http://127.0.0.1:{port}"))?)
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("Clash-Verge-GPUI/", env!("CARGO_PKG_VERSION")))
            .build()?;
        let report = Arc::make_mut(state);
        let stream = match check {
            Check::Media(index) => {
                let mut items = Vec::new();
                for i in targets(index, report.media.len())? {
                    let entry = &mut report.media[i];
                    *entry = UnlockItem::pending(&entry.name);
                    items.push((i, entry.name.clone()));
                }
                stream::iter(items)
                    .map(move |(i, name)| {
                        let client = client.clone();
                        async move {
                            let result = check_media_unlock_item(&client, &name)
                                .await
                                .unwrap_or_else(|_| UnlockItem::checked(&name, "Failed", None));
                            Outcome::Media(i, result)
                        }
                    })
                    .buffer_unordered(4)
                    .boxed()
            }
            Check::Sites(index) => {
                let indices = targets(index, SITES.len())?;
                for i in indices.clone() {
                    report.sites[i] = None;
                }
                stream::iter(indices)
                    .map(move |i| {
                        let client = client.clone();
                        async move {
                            let start = Instant::now();
                            let value = match client.get(SITES[i].1).send().await {
                                Ok(response) if response.status().is_success() => {
                                    start.elapsed().as_millis().max(1) as u64
                                }
                                _ => 0,
                            };
                            Outcome::Site(i, value)
                        }
                    })
                    .buffer_unordered(4)
                    .boxed()
            }
            Check::Ip => {
                report.ip = None;
                report.ip_failed = false;
                stream::once(async move { Outcome::Ip(lookup(&client).await.ok()) }).boxed()
            }
        };
        report.running = Some(check);
        self.pending = Some(stream);
        Ok(())
    }

    pub(crate) async fn next(&mut self) -> Option<Outcome> {
        match self.pending.as_mut() {
            Some(stream) => stream.next().await,
            None => std::future::pending().await,
        }
    }

    pub(crate) fn apply(&mut self, outcome: Option<Outcome>, state: &mut Arc<Diagnostics>) {
        let report = Arc::make_mut(state);
        match outcome {
            Some(Outcome::Media(index, item)) => report.media[index] = item,
            Some(Outcome::Site(index, time)) => report.sites[index] = Some(time),
            Some(Outcome::Ip(info)) => {
                report.ip_failed = info.is_none();
                report.ip = info;
            }
            None => {
                self.pending = None;
                report.running = None;
            }
        }
    }
}

fn targets(index: Option<usize>, len: usize) -> Result<std::ops::Range<usize>> {
    if let Some(i) = index {
        ensure!(i < len, "测试项不存在");
        Ok(i..i + 1)
    } else {
        Ok(0..len)
    }
}

async fn lookup(client: &Client) -> Result<IpInfo> {
    let mut response = client.get("https://api.ip.sb/geoip").send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= 65536, "IP response too large");
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).context("Invalid IP response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_releases_the_active_check_and_preserves_completed_items() -> Result<()> {
        let mut checks = Checks::default();
        let mut state = Arc::new(Diagnostics::default());
        assert!(checks.start(0, Check::Ip, &mut state).is_err());
        assert!(checks.start(1, Check::Sites(Some(SITES.len())), &mut state).is_err());
        checks.start(1, Check::Sites(None), &mut state)?;
        checks.apply(Some(Outcome::Site(0, 34)), &mut state);
        assert!(checks.start(1, Check::Ip, &mut state).is_err());
        checks.apply(None, &mut state);
        assert!(state.running.is_none());
        checks.start(1, Check::Sites(Some(1)), &mut state)?;
        assert_eq!(state.sites[0], Some(34));
        assert_eq!(state.sites[1], None);
        checks.apply(None, &mut state);
        Ok(())
    }
}
