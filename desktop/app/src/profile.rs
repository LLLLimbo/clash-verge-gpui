use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{ErrorKind, Read as _, Write as _},
    path::Path,
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use clash_verge_network::NetworkClient;
use clash_verge_profile::{ProxyChain, proxy_chain};
use clash_verge_subscription::{decode_subscription, parse_subscription_url};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use tempfile::NamedTempFile;

use crate::{ChainAction, Mode, Snapshot, Usage, can_select, group, member_name, protected::ProtectedText};

pub const DEFAULT_PROFILE: &str = include_str!("default.yaml");
const MAX_SIZE: usize = 8 * 1024 * 1024;
const FILE: &str = "client.json";
const PROFILE_KEYS: &[&str] = &[
    "mode",
    "log-level",
    "ipv6",
    "unified-delay",
    "tcp-concurrent",
    "find-process-mode",
    "geodata-mode",
    "proxies",
    "proxy-groups",
    "proxy-providers",
    "rules",
    "sub-rules",
    "hosts",
];

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Profile {
    pub(crate) name: String,
    #[serde(default)]
    custom_name: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<ProtectedText>,
    pub(crate) source: ProtectedText,
    pub(crate) mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) home_group: String,
    #[serde(default)]
    pub(crate) dns: crate::DnsSettings,
    pub(crate) choices: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) chains: BTreeMap<String, ProxyChain>,
    #[serde(default)]
    pub(crate) subscription: Option<ProtectedText>,
    #[serde(default)]
    pub(crate) usage: Option<Usage>,
    #[serde(default)]
    updated: Option<u64>,
}

impl Profile {
    pub(crate) fn new(name: String, source: String) -> Self {
        Self {
            name,
            custom_name: false,
            description: None,
            source: source.into(),
            mode: None,
            home_group: String::new(),
            dns: crate::DnsSettings::default(),
            choices: BTreeMap::new(),
            chains: BTreeMap::new(),
            subscription: None,
            usage: None,
            updated: None,
        }
    }

    pub(crate) fn edit(&mut self, name: &str, description: &str) -> Result<()> {
        let name = name.trim();
        let description = description.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "请输入 1 至 100 个字符的配置名称"
        );
        ensure!(
            description.chars().count() <= 256 && !description.chars().any(char::is_control),
            "描述最多为 256 个字符"
        );
        self.custom_name |= name != self.name;
        self.name = name.to_owned();
        self.description = (!description.is_empty()).then(|| description.to_owned().into());
        Ok(())
    }

    pub(crate) fn retain_info(&mut self, previous: &Self) {
        self.custom_name = previous.custom_name;
        if previous.custom_name {
            self.name.clone_from(&previous.name);
        }
        self.description.clone_from(&previous.description);
    }

    pub(crate) fn mark_updated(&mut self) {
        self.updated = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|value| value.as_secs());
    }

    pub(crate) fn summary(&self) -> crate::ProfileSummary {
        let host = self
            .subscription
            .as_ref()
            .and_then(|url| parse_subscription_url(&url.text).ok()?.host_str().map(str::to_owned));
        crate::ProfileSummary {
            host,
            description: self.description.as_ref().map(|text| Arc::clone(&text.text)),
            updated: self.updated,
            usage: self.usage,
        }
    }

    pub(crate) fn active_chain(&self, group: &str) -> Option<&ProxyChain> {
        let chain = self.chains.get(group)?;
        (self.choices.get(group)? == chain.name.as_str()).then_some(chain)
    }

    pub(crate) fn choose(&mut self, name: &str, node: Option<&str>) {
        if let Some(node) = node {
            self.choices.insert(name.to_owned(), node.to_owned());
        } else {
            self.choices.remove(name);
        }
    }

    pub(crate) fn configure_chain(&mut self, state: &Snapshot, name: &str, action: ChainAction) -> Result<()> {
        let view = state.view.as_deref().context("内核未启动")?;
        let live = group(view, name).context("找不到代理组")?;
        ensure!(can_select(live), "此策略不支持代理链");
        let member = |node: &str| live.members.iter().any(|item| member_name(item) == node);
        let active = self.active_chain(name);
        match action {
            ChainAction::Connect(nodes) => {
                let previous = match active {
                    Some(chain) => chain.previous.clone(),
                    None if live.proxy_type == "URLTest" => live.fixed.clone().filter(|node| !node.is_empty()),
                    None => live.now.clone(),
                };
                let chain = ProxyChain::connect(name, nodes.into_iter().map(Into::into).collect(), previous, |node| {
                    state.chain_nodes.contains(node) && member(node)
                })?;
                self.choose(name, Some(chain.name.as_str()));
                self.chains.insert(name.to_owned(), chain);
            }
            ChainAction::Disconnect | ChainAction::Delete => {
                if let Some(chain) = active {
                    let previous = chain.previous.clone().filter(|node| member(node.as_str()));
                    self.choose(name, previous.as_deref());
                }
                if matches!(action, ChainAction::Delete) {
                    self.chains.remove(name);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn import(path: &Path) -> Result<Self> {
        let name = path
            .file_stem()
            .context("Missing profile name")?
            .to_string_lossy()
            .into_owned();
        let mut source = String::new();
        File::open(path)?
            .take(MAX_SIZE as u64 + 1)
            .read_to_string(&mut source)?;
        ensure!(source.len() <= MAX_SIZE, "Profile exceeds 8 MiB");
        Ok(Self::new(name, source))
    }

    pub(crate) async fn fetch(input: String) -> Result<Self> {
        let url = parse_subscription_url(input.trim()).map_err(|_| anyhow::anyhow!("请粘贴完整的 HTTPS 订阅地址"))?;
        let host = url.host_str().context("订阅地址缺少主机名")?;
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && matches!(host, "127.0.0.1" | "[::1]" | "localhost")),
            "请使用 HTTPS 订阅地址"
        );
        let client = NetworkClient::builder()
            .user_agent(Some(format!("Clash-Verge-GPUI/{}", env!("CARGO_PKG_VERSION"))))
            .timeout_secs(Some(15))
            .build()?;
        let response = client
            .get(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("下载订阅失败，请检查地址和网络连接"))?;
        ensure!(response.status().is_success(), "订阅服务器返回 {}", response.status());
        let document = decode_subscription(&url, response.headers(), response.text())
            .map_err(|_| anyhow::anyhow!("订阅内容不是有效的 Clash YAML 配置"))?;
        let name = document
            .filename
            .as_deref()
            .filter(|name| response.headers().contains_key("content-disposition") && !name.trim().is_empty())
            .unwrap_or(host)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(100)
            .collect();
        let mut profile = Self::new(name, document.body.to_owned());
        profile.subscription = Some(url.to_string().into());
        profile.usage = document.usage.map(|value| Usage {
            used: value.upload.saturating_add(value.download),
            total: value.total,
            expire: value.expire,
        });
        Ok(profile)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Store {
    version: u8,
    pub(crate) profiles: Vec<Profile>,
    pub(crate) active: usize,
    pub(crate) port: u16,
    #[serde(default)]
    pub(crate) network: crate::model::NetworkSettings,
    #[serde(default)]
    pub(crate) dark: bool,
    #[serde(default)]
    pub(crate) layout: crate::Layout,
    #[serde(default)]
    pub(crate) shortcut: bool,
    #[serde(default = "enabled")]
    pub(crate) follow_parent: bool,
    #[serde(default)]
    pub(crate) close_previous: bool,
}

const fn enabled() -> bool {
    true
}

impl Default for Store {
    fn default() -> Self {
        Self {
            version: 1,
            profiles: vec![Profile::new("本地配置".to_owned(), DEFAULT_PROFILE.to_owned())],
            active: 0,
            port: 0,
            network: crate::model::NetworkSettings::default(),
            dark: false,
            layout: crate::Layout::default(),
            shortcut: false,
            follow_parent: true,
            close_previous: false,
        }
    }
}

pub struct Config {
    pub(crate) runtime: Mapping,
    pub(crate) tun: Option<crate::model::TunConfig>,
    pub(crate) excluded: Vec<String>,
    pub(crate) chain_nodes: Arc<HashSet<String>>,
}

impl Snapshot {
    pub fn runtime_yaml(&self) -> Result<String> {
        let mut runtime = self.config.as_ref().context("内核尚未启动")?.runtime.clone();
        runtime.insert("mode".into(), serde_yaml_ng::to_value(self.mode)?);
        if let Some(tun) = runtime.get_mut("tun").and_then(Value::as_mapping_mut) {
            tun.insert("enable".into(), self.network.tun.into());
        }
        Ok(serde_yaml_ng::to_string(&runtime)?)
    }
}

impl Store {
    pub(crate) fn load(dir: &Path) -> Result<Self> {
        match std::fs::read(dir.join(FILE)) {
            Ok(bytes) => {
                let store: Self = serde_json::from_slice(&bytes).context("Invalid client.json")?;
                ensure!(
                    store.version == 1 && store.active < store.profiles.len(),
                    "Invalid profile index or version"
                );
                Ok(store)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) async fn persist(&self, dir: &Path) -> Result<()> {
        let data = self.clone();
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut file = NamedTempFile::new_in(&dir)?;
            serde_json::to_writer_pretty(&mut file, &data)?;
            file.flush()?;
            file.as_file().sync_all()?;
            file.persist(dir.join(FILE))?;
            Ok::<_, anyhow::Error>(())
        })
        .await?
        .context("Could not save client.json")
    }

    pub(crate) fn current(&self) -> &Profile {
        &self.profiles[self.active]
    }

    pub(crate) async fn save_applied(&self, dir: &Path) -> Result<()> {
        self.persist(dir).await.context("Applied to Mihomo but not saved")
    }

    pub(crate) fn current_mut(&mut self) -> &mut Profile {
        &mut self.profiles[self.active]
    }

    pub(crate) fn compile(&self) -> Result<Config> {
        let profile = self.current();
        ensure!(profile.source.text.len() <= MAX_SIZE, "Profile exceeds 8 MiB");
        let mut doc: Value = serde_yaml_ng::from_str(&profile.source.text)?;
        doc.apply_merge()?;
        let Value::Mapping(mut runtime) = doc else {
            anyhow::bail!("Expected a YAML mapping");
        };
        let tun = self.network.tun.then(|| crate::model::TunConfig {
            stack: self.network.stack,
            routing: self.network.routing.clone(),
            dns: profile.dns.clone(),
        });
        let excluded = prepare(&mut runtime, self.port, self.network.lan.as_ref(), tun.as_ref())?;
        if let Some(mode) = profile.mode {
            runtime.insert("mode".into(), serde_yaml_ng::to_value(mode)?);
        }
        let chain_nodes = runtime
            .get("proxies")
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(|node| node.get("name")?.as_str().map(str::to_owned))
            .collect();
        proxy_chain::apply(
            &mut runtime,
            profile
                .chains
                .keys()
                .filter_map(|name| Some((name.as_str(), profile.active_chain(name)?))),
        );
        Ok(Config {
            runtime,
            tun,
            excluded,
            chain_nodes: Arc::new(chain_nodes),
        })
    }
}

pub(crate) fn prepare(
    runtime: &mut Mapping,
    port: u16,
    lan: Option<&crate::LanInterface>,
    tun: Option<&crate::model::TunConfig>,
) -> Result<Vec<String>> {
    ensure!(
        ["proxies", "proxy-groups", "rules"]
            .iter()
            .any(|key| runtime.contains_key(*key)),
        "Profile must contain proxies, proxy-groups or rules"
    );
    if let Some(providers) = runtime.get("proxy-providers") {
        for item in providers.as_mapping().context("Invalid proxy-providers")?.values() {
            ensure!(
                item.get("type").and_then(Value::as_str) == Some("inline"),
                "Only inline proxy providers are supported"
            );
        }
    }
    let mut excluded = Vec::new();
    runtime.retain(|key, _| {
        let key = key.as_str().unwrap_or_default();
        let keep = PROFILE_KEYS.contains(&key);
        if !keep {
            excluded.push(key.to_owned());
        }
        keep
    });
    crate::network::lan::prepare(runtime, port, lan)?;
    runtime.insert("external-controller".into(), "".into());
    let mut persistence = Mapping::new();
    persistence.insert("store-selected".into(), false.into());
    runtime.insert("profile".into(), persistence.into());
    if let Some(config) = tun {
        crate::network::tun::prepare(runtime, config)?;
    }
    Ok(excluded)
}

#[cfg(test)]
mod tests {
    use super::Store;
    use serde_yaml_ng::Value;

    #[tokio::test]
    async fn legacy_subscription_and_source_are_protected_on_the_next_save() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("client.json");
        let source = "rules: ['MATCH,DIRECT']\n# 本地测试 YAML";
        let address = "https://example.invalid/?token=private-test";
        let legacy = serde_json::json!({
            "version": 1, "active": 0, "port": 0,
            "profiles": [{"name": "本地", "source": source, "subscription": address, "mode": null, "choices": {}}]
        });
        std::fs::write(&file, serde_json::to_vec(&legacy)?)?;
        let store = Store::load(dir.path())?;
        store.persist(dir.path()).await?;
        let protected = std::fs::read_to_string(&file)?;
        assert!(!protected.contains("MATCH,DIRECT"));
        assert!(!protected.contains("private-test"));
        let restored = Store::load(dir.path())?;
        assert_eq!(restored.current().source.text.as_ref(), source);
        assert_eq!(
            restored
                .current()
                .subscription
                .as_ref()
                .map(|value| value.text.as_ref()),
            Some(address)
        );
        restored.persist(dir.path()).await?;
        assert_eq!(std::fs::read_to_string(&file)?, protected);
        let mut broken: serde_json::Value = serde_json::from_str(&protected)?;
        broken["profiles"][0]["source"]["dpapi"] = "invalid".into();
        std::fs::write(&file, serde_json::to_vec(&broken)?)?;
        assert!(Store::load(dir.path()).is_err());
        assert_eq!(std::fs::read(&file)?, serde_json::to_vec(&broken)?);
        Ok(())
    }

    #[test]
    fn imported_settings_cannot_take_over_the_host() -> anyhow::Result<()> {
        let mut store = Store::default();
        store.current_mut().source = "rules: [MATCH,DIRECT]\nmixed-port: 7890\nallow-lan: true\ntun: {enable: true}\nexternal-controller: 0.0.0.0:9090\nlisteners: [{}]".into();
        let config = store.compile()?;
        assert_eq!(config.runtime["mixed-port"], Value::from(0u16));
        assert_eq!(config.runtime["allow-lan"], Value::from(false));
        assert_eq!(config.runtime["external-controller"], Value::from(""));
        assert!(!config.runtime.contains_key("tun"));
        assert!(!config.runtime.contains_key("listeners"));
        assert_eq!(config.excluded.len(), 5);
        Ok(())
    }

    #[test]
    fn lan_access_is_local_to_the_session_and_cannot_be_widened_by_a_profile() -> anyhow::Result<()> {
        let mut store = Store::default();
        store.current_mut().source = "rules: ['MATCH,DIRECT']\nallow-lan: true\nbind-address: '*'\nlan-allowed-ips: ['0.0.0.0/0']\nlisteners: [{}]\nexternal-controller: '0.0.0.0:9090'".into();
        store.network.resume = true;
        store.network.lan = Some(crate::LanInterface {
            name: "Wi-Fi".into(),
            address: "192.168.4.6/24".parse()?,
            luid: 123,
        });
        assert!(store.compile().is_err());
        store.port = 17897;
        let config = store.compile()?.runtime;
        assert_eq!(config["allow-lan"], true);
        assert_eq!(config["bind-address"], "127.0.0.1");
        assert_eq!(
            config["lan-allowed-ips"],
            serde_yaml_ng::to_value(["127.0.0.1/32", "192.168.4.0/24"])?
        );
        assert_eq!(config["external-controller"], "");
        assert_eq!(config["listeners"][0]["listen"], "192.168.4.6");
        assert_eq!(config["listeners"][0]["port"], 17897);
        assert_eq!(config["listeners"][0]["udp"], false);
        let restored: Store = serde_json::from_slice(&serde_json::to_vec(&store)?)?;
        assert!(restored.network.resume && restored.network.lan.is_none());
        let config = restored.compile()?.runtime;
        assert_eq!(config["allow-lan"], false);
        assert!(!config.contains_key("listeners") && !config.contains_key("lan-allowed-ips"));
        Ok(())
    }

    #[test]
    fn invalid_or_unsupported_profiles_do_not_replace_the_active_config() {
        let mut store = Store::default();
        for text in [
            "not a mapping",
            "rules: [",
            "port: 1234",
            "rules: []\nproxy-providers: {a: {type: file}}",
        ] {
            store.current_mut().source = text.into();
            assert!(store.compile().is_err());
        }
    }
}
