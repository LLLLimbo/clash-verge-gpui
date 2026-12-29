use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use clash_verge_profile::ProxyChain;
use clash_verge_proxy_view::{
    DelayHistory, ProviderSnapshot, ProxyCapabilities, ProxyGroupView, ProxyMemberRef, ProxyProviderVehicleType,
    ProxySnapshot, ProxySubscriptionInfo, ProxyViewInput, ProxyViewV1, runtime_groups,
};
use serde::Deserialize;
use serde_yaml_ng::Mapping;
use tristr::TriStr;

use crate::{Mode, Snapshot, pipe::Pipe};

pub fn member_name(member: &ProxyMemberRef) -> &str {
    match member {
        ProxyMemberRef::Node { name, .. }
        | ProxyMemberRef::Group { name }
        | ProxyMemberRef::Unresolved { name, .. } => name,
    }
}

pub fn group<'a>(view: &'a ProxyViewV1, name: &str) -> Option<&'a ProxyGroupView> {
    view.global.iter().chain(&view.groups).find(|item| item.name == name)
}

pub fn can_select(group: &ProxyGroupView) -> bool {
    matches!(group.proxy_type.as_str(), "Selector" | "URLTest")
}

pub(crate) fn automatic(group: &ProxyGroupView) -> bool {
    matches!(group.proxy_type.as_str(), "URLTest" | "Fallback" | "Smart")
        && group.fixed.as_deref().is_none_or(str::is_empty)
}

pub(crate) async fn check_automatic(pipe: Pipe, before: Arc<ProxyViewV1>) -> Option<Arc<ProxyViewV1>> {
    #[derive(Deserialize)]
    struct Selection {
        name: TriStr,
        now: Option<TriStr>,
    }
    #[derive(Deserialize)]
    struct Groups {
        proxies: Vec<Selection>,
    }

    let groups = pipe.get::<Groups>("/group").await.ok()?;
    let changed = groups.proxies.iter().any(|selection| {
        group(&before, &selection.name)
            .is_some_and(|item| automatic(item) && item.now.as_deref() != selection.now.as_deref())
    });
    changed.then_some(before)
}

pub(crate) fn selector_to_follow<'a>(state: &Snapshot, config: &'a Mapping, name: &str) -> Option<&'a str> {
    if !state.follow_parent || state.mode != Mode::Rule {
        return None;
    }
    let view = state.view.as_deref()?;
    let parent = clash_verge_proxy_view::parent_selector(config, name)?;
    let current = group(view, parent)?;
    if current.proxy_type != "Selector" || current.now.as_deref() == Some(name) {
        return None;
    }
    let groups = view
        .groups
        .iter()
        .chain(&view.global)
        .map(|item| (item.name.as_str(), item.now.as_deref()));
    let destinations = state.rules.iter().map(|rule| rule.proxy.as_str());
    (!clash_verge_proxy_view::rules_reach(groups, destinations, name)).then_some(parent)
}

pub(crate) async fn close_previous<'a>(
    pipe: &Pipe,
    previous: &ProxyViewV1,
    current: &ProxyViewV1,
    names: impl IntoIterator<Item = &'a str> + Send,
) -> Result<()> {
    #[derive(Deserialize)]
    struct Active {
        connections: Option<Vec<Route>>,
    }
    #[derive(Deserialize)]
    struct Route {
        id: String,
        chains: Vec<String>,
    }

    let changed = names
        .into_iter()
        .filter_map(|name| {
            let before = group(previous, name)?.now.as_deref()?;
            (Some(before) != group(current, name)?.now.as_deref()).then_some((name, before))
        })
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return Ok(());
    }
    let active: Active = pipe.get("/connections").await?;
    for item in active.connections.into_iter().flatten() {
        if changed
            .iter()
            .any(|(name, node)| item.chains.iter().any(|s| s == name) && item.chains.iter().any(|s| s == node))
        {
            pipe.close_connection(Some(&item.id)).await?;
        }
    }
    Ok(())
}

pub(crate) fn validate_selection(view: &ProxyViewV1, name: &str, node: Option<&str>) -> Result<()> {
    let selected = group(view, name).with_context(|| format!("找不到代理组 “{name}”"))?;
    ensure!(can_select(selected), "Group is managed by the core");
    if let Some(node) = node {
        ensure!(
            selected.members.iter().any(|item| member_name(item) == node),
            "Unknown proxy"
        );
    } else {
        ensure!(
            selected.proxy_type == "URLTest",
            "Only URLTest supports automatic selection"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Proxies {
    proxies: HashMap<TriStr, Proxy>,
}

#[derive(Deserialize)]
struct Providers {
    providers: BTreeMap<TriStr, Provider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    vehicle_type: TriStr,
    proxies: Vec<Proxy>,
    updated_at: Option<TriStr>,
    subscription_info: Option<Subscription>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Subscription {
    upload: i64,
    download: i64,
    total: i64,
    expire: i64,
}

#[derive(Deserialize)]
struct History {
    time: TriStr,
    delay: u16,
}

#[derive(Default, Deserialize)]
struct Proxy {
    #[serde(rename = "dialer-proxy")]
    dialer_proxy: Option<TriStr>,
    name: TriStr,
    #[serde(rename = "type")]
    kind: TriStr,
    all: Option<Vec<TriStr>>,
    fixed: Option<TriStr>,
    hidden: Option<bool>,
    icon: Option<TriStr>,
    now: Option<TriStr>,
    #[serde(rename = "testUrl")]
    test_url: Option<TriStr>,
    id: Option<TriStr>,
    #[serde(default)]
    history: Vec<History>,
    #[serde(default)]
    udp: bool,
    #[serde(default)]
    xudp: bool,
    #[serde(default)]
    tfo: bool,
    #[serde(default)]
    mptcp: bool,
    #[serde(default)]
    smux: bool,
}

impl From<Proxy> for ProxySnapshot {
    fn from(proxy: Proxy) -> Self {
        Self {
            dialer_proxy: proxy.dialer_proxy.filter(|name| !name.is_empty()),
            name: proxy.name,
            proxy_type: proxy.kind,
            all: proxy.all,
            fixed: proxy.fixed,
            hidden: proxy.hidden,
            icon: proxy.icon,
            now: proxy.now,
            test_url: proxy.test_url,
            id: proxy.id,
            history: proxy
                .history
                .into_iter()
                .map(|item| DelayHistory {
                    time: item.time,
                    delay: item.delay,
                })
                .collect(),
            capabilities: ProxyCapabilities {
                udp: proxy.udp,
                xudp: proxy.xudp,
                tfo: proxy.tfo,
                mptcp: proxy.mptcp,
                smux: proxy.smux,
            },
        }
    }
}

impl Provider {
    fn snapshot(self) -> Option<ProviderSnapshot> {
        Some(ProviderSnapshot {
            vehicle_type: match self.vehicle_type.as_str() {
                "HTTP" => ProxyProviderVehicleType::Http,
                "File" => ProxyProviderVehicleType::File,
                "Inline" => ProxyProviderVehicleType::Inline,
                _ => return None,
            },
            proxies: self.proxies.into_iter().map(Into::into).collect(),
            updated_at: self.updated_at,
            subscription_info: self.subscription_info.map(|info| ProxySubscriptionInfo {
                upload: info.upload,
                download: info.download,
                total: info.total,
                expire: info.expire,
            }),
        })
    }
}

fn build_view(config: &Mapping, proxies: Proxies, providers: Option<Providers>) -> ProxyViewV1 {
    let (runtime_group_order, group_scopes) = runtime_groups(Some(config));
    ProxyViewInput {
        runtime_group_order,
        group_scopes,
        proxies: proxies
            .proxies
            .into_iter()
            .map(|(name, proxy)| (name, proxy.into()))
            .collect(),
        providers: providers.map(|items| {
            items
                .providers
                .into_iter()
                .filter_map(|(name, provider)| Some((name, provider.snapshot()?)))
                .collect()
        }),
    }
    .into_view()
}

pub(crate) async fn load(pipe: &Pipe, config: &Mapping, chains: &BTreeMap<String, ProxyChain>) -> Result<ProxyViewV1> {
    let (proxies, providers) = tokio::join!(pipe.get("/proxies"), pipe.get("/providers/proxies"));
    let mut proxies: Proxies = proxies?;
    for (name, chain) in chains {
        if let Some(group) = proxies.proxies.get_mut(name.as_str())
            && matches!(group.kind.as_str(), "Selector" | "URLTest")
            && let Some(members) = &mut group.all
        {
            chain.promote(members);
            proxies.proxies.entry(chain.name.clone()).or_insert_with(|| Proxy {
                name: chain.name.clone(),
                kind: "Chain".into(),
                ..Proxy::default()
            });
        }
    }
    Ok(build_view(config, proxies, providers.ok()))
}

#[cfg(test)]
mod tests {
    use super::{ProxyMemberRef, build_view, validate_selection};
    use clash_verge_proxy_view::ProxyViewProviderState;

    #[test]
    fn provider_scope_and_degraded_selection_are_preserved() -> anyhow::Result<()> {
        let config = serde_yaml_ng::from_str("proxy-groups: [{name: Test, use: [b]}]")?;
        let proxies = r#"{"proxies":{"Test":{"name":"Test","type":"Selector","all":["shared"]}}}"#;
        let providers = serde_json::from_str(
            r#"{"providers":{
            "a":{"vehicleType":"HTTP","proxies":[{"name":"shared","type":"Direct"}]},
            "b":{"vehicleType":"Inline","proxies":[{"name":"shared","type":"Shadowsocks"}]}}}"#,
        )?;
        let ready = build_view(&config, serde_json::from_str(proxies)?, Some(providers));
        let Some(ProxyMemberRef::Node { record_id, .. }) = ready.groups[0].members.first() else {
            anyhow::bail!("provider scope was lost");
        };
        assert_eq!(ready.records[record_id].proxy_type, "Shadowsocks");
        let degraded = build_view(&config, serde_json::from_str(proxies)?, None);
        assert_eq!(degraded.provider_state, ProxyViewProviderState::Unavailable);
        validate_selection(&degraded, "Test", Some("shared"))?;
        assert!(validate_selection(&degraded, "Test", None).is_err());
        assert!(validate_selection(&degraded, "Test", Some("missing")).is_err());
        Ok(())
    }
}
