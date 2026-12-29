use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};
use clash_verge_proxy_view::{ProxyMemberRef, ProxyNodeSource, ProxyViewV1};
use futures::{
    StreamExt as _,
    stream::{self, BoxStream},
};
use hyper::Uri;
use serde::Deserialize;
use tokio::time::{Instant, sleep_until};

use crate::{
    group, member_name,
    pipe::{Pipe, encode},
};

#[derive(Clone)]
pub struct DelayReport {
    pub group: String,
    pub total: usize,
    pub results: HashMap<String, u16>,
    pub running: bool,
    pub target: Option<String>,
    url: String,
}

#[derive(Deserialize)]
struct Measurement {
    delay: u16,
}

type Batch = Vec<(String, u16)>;

#[derive(Default)]
pub(crate) struct Probe {
    stream: Option<BoxStream<'static, Batch>>,
    next: Option<Instant>,
}

fn endpoint(view: &ProxyViewV1, member: &ProxyMemberRef) -> Option<String> {
    let name = match member {
        ProxyMemberRef::Node { record_id, .. } => {
            let record = view.records.get(record_id)?;
            if matches!(
                record.proxy_type.as_str(),
                "Reject" | "RejectDrop" | "Pass" | "Compatible" | "Chain"
            ) {
                return None;
            }
            match &record.source {
                ProxyNodeSource::Core { proxy_name } => proxy_name,
                ProxyNodeSource::Provider {
                    provider_name,
                    proxy_name,
                } => {
                    return Some(format!(
                        "/providers/proxies/{}/{}/healthcheck",
                        encode(provider_name),
                        encode(proxy_name)
                    ));
                }
            }
        }
        ProxyMemberRef::Group { name } => name,
        ProxyMemberRef::Unresolved { .. } => return None,
    };
    Some(format!("/proxies/{}/delay", encode(name)))
}

pub(crate) enum Scope<'a> {
    Search(&'a str),
    One(&'a str, Option<&'a DelayReport>),
}

impl Probe {
    pub(crate) fn start(
        &mut self,
        pipe: Pipe,
        view: &ProxyViewV1,
        name: String,
        scope: Scope<'_>,
        url: &str,
    ) -> Result<Arc<DelayReport>> {
        ensure!(self.stream.is_none(), "已有延迟测试正在运行");
        let url = url.trim();
        let uri: Uri = url.parse().context("测试地址格式无效")?;
        ensure!(
            matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some(),
            "请输入 HTTP 或 HTTPS 测试地址"
        );
        let mut results = HashMap::new();
        let (query, target) = match scope {
            Scope::Search(filter) => (filter.trim().to_lowercase(), None),
            Scope::One(node, last) => {
                if let Some(last) = last.filter(|r| r.group == name && r.url == url) {
                    results.clone_from(&last.results);
                    results.remove(node);
                }
                (String::new(), Some(node.to_owned()))
            }
        };
        let selected = group(view, &name).context("找不到代理组")?;
        let targets = selected
            .members
            .iter()
            .filter(|member| {
                if let Some(single) = target.as_deref() {
                    member_name(member) == single
                } else {
                    query.is_empty() || member_name(member).to_lowercase().contains(&query)
                }
            })
            .filter_map(|member| Some((member_name(member).to_owned(), endpoint(view, member)?)))
            .collect::<HashMap<_, _>>();
        ensure!(!targets.is_empty(), "当前筛选范围内没有可测速的节点");
        let total = targets.len() + results.len();
        let query = format!("?url={}&timeout=4000", encode(url));
        let measurements = stream::iter(targets)
            .map(move |(node, path)| {
                let pipe = pipe.clone();
                let path = format!("{path}{query}");
                async move {
                    let ms = pipe.get::<Measurement>(&path).await.map_or(0, |result| result.delay);
                    (node, ms)
                }
            })
            .buffer_unordered(8)
            .ready_chunks(64);
        self.stream = Some(measurements.boxed());
        Ok(Arc::new(DelayReport {
            group: name,
            total,
            results,
            target,
            url: url.to_owned(),
            running: true,
        }))
    }

    pub(crate) fn cancel(&mut self, report: &mut Option<Arc<DelayReport>>) {
        *self = Self::default();
        if let Some(report) = report {
            Arc::make_mut(report).running = false;
        }
    }

    pub(crate) async fn next(&mut self) -> Option<Batch> {
        let Some(measurements) = &mut self.stream else {
            return std::future::pending().await;
        };
        if let Some(next) = self.next {
            sleep_until(next).await;
        }
        measurements.next().await
    }

    pub(crate) fn apply(&mut self, report: &mut Option<Arc<DelayReport>>, batch: Option<Batch>) {
        let (Some(report), Some(values)) = (report.as_mut(), batch) else {
            self.cancel(report);
            return;
        };
        let report = Arc::make_mut(report);
        report.results.extend(values);
        if report.results.len() == report.total {
            report.running = false;
            *self = Self::default();
        } else {
            self.next = Some(Instant::now() + Duration::from_millis(80));
        }
    }
}
