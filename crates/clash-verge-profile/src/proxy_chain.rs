use crate::ProxyChain;
use serde_yaml_ng::{Mapping, Value};
use std::collections::HashMap;
use tristr::TriStr;

const PREFIX: &str = "🔗\u{2009}";

#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    #[error("A chain needs at least two nodes")]
    TooShort,
    #[error("Proxy unavailable: {0}")]
    Unavailable(TriStr),
}

impl ProxyChain {
    pub fn connect(
        group: &str,
        nodes: Vec<TriStr>,
        previous: Option<TriStr>,
        available: impl Fn(&str) -> bool,
    ) -> Result<Self, ChainError> {
        if nodes.len() < 2 {
            return Err(ChainError::TooShort);
        }
        for node in &nodes {
            if node.starts_with(PREFIX) || !available(node.as_str()) {
                return Err(ChainError::Unavailable(node.clone()));
            }
        }
        let path = nodes.iter().map(|node| node.as_str()).collect::<Vec<_>>().join(" → ");
        Ok(Self {
            name: format!("{PREFIX}{path} 〔{group}〕").into(),
            nodes,
            previous,
        })
    }

    pub fn promote<T: AsRef<str> + From<String>>(&self, members: &mut Vec<T>) {
        if let Some(index) = members.iter().position(|item| item.as_ref() == self.name.as_str()) {
            members[..=index].rotate_right(1);
        } else {
            members.insert(0, self.name.to_string().into());
        }
    }
}

fn names(nodes: &[Value]) -> impl Iterator<Item = &str> {
    nodes.iter().filter_map(|node| node.get("name")?.as_str())
}

fn build_chain(chain: &ProxyChain, originals: &HashMap<&str, &Value>) -> Option<Vec<Value>> {
    let (entry, hops) = chain.nodes.split_first()?;
    originals.get(entry.as_str())?;
    let mut previous = entry.to_string();
    let mut copies = Vec::new();
    for (index, hop) in hops.iter().enumerate() {
        let mut copy = originals.get(hop.as_str())?.as_mapping()?.clone();
        let name = if index + 1 == hops.len() {
            chain.name.to_string()
        } else {
            format!("{} · {}", chain.name, index + 1)
        };
        copy.insert("name".into(), name.clone().into());
        copy.insert("dialer-proxy".into(), previous.into());
        copies.push(Value::Mapping(copy));
        previous = name;
    }
    Some(copies)
}

pub fn isolate_generated(proxies: &[Value], groups: &mut Vec<Value>, pattern_to_hide: &str) {
    if !names(groups).any(|name| name == "GLOBAL") {
        let members = ["DIRECT", "REJECT"]
            .into_iter()
            .chain(names(proxies))
            .chain(names(groups))
            .map(Value::from)
            .collect();
        let mut global = Mapping::new();
        global.insert("name".into(), "GLOBAL".into());
        global.insert("type".into(), "select".into());
        global.insert("proxies".into(), Value::Sequence(members));
        groups.push(Value::Mapping(global));
    }

    for group in groups.iter_mut().filter_map(Value::as_mapping_mut) {
        if ["include-all", "include-all-proxies"]
            .iter()
            .any(|key| group.get(*key).and_then(Value::as_bool) == Some(true))
        {
            let filter = group
                .get("filter")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .split('`')
                .map(|pattern| format!("^(?!{pattern_to_hide}).*(?:{pattern})"))
                .collect::<Vec<_>>()
                .join("`");
            group.insert("filter".into(), filter.into());
        }
    }
}

pub fn apply<'a>(config: &mut Mapping, chains: impl Iterator<Item = (&'a str, &'a ProxyChain)>) {
    let selected: HashMap<_, _> = chains.collect();
    if selected.is_empty() {
        return;
    }
    let proxies = config
        .get("proxies")
        .and_then(Value::as_sequence)
        .map_or(&[][..], Vec::as_slice);
    let originals = proxies
        .iter()
        .filter_map(|p| Some((p.get("name")?.as_str()?, p)))
        .collect::<HashMap<_, _>>();
    let mut groups = config
        .get("proxy-groups")
        .and_then(Value::as_sequence)
        .cloned()
        .unwrap_or_default();
    isolate_generated(proxies, &mut groups, PREFIX);
    let mut generated = Vec::new();
    for group in groups.iter_mut().filter_map(Value::as_mapping_mut) {
        let Some(name) = group.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(chain) = selected.get(name) else {
            continue;
        };
        if group.get("type").and_then(Value::as_str) != Some("select") {
            group.insert("type".into(), "select".into());
        }
        if let Some(copies) = build_chain(chain, &originals) {
            generated.extend(copies);
        } else {
            let mut unavailable = Mapping::new();
            unavailable.insert("name".into(), chain.name.as_str().into());
            unavailable.insert("type".into(), "reject".into());
            generated.push(Value::Mapping(unavailable));
        }
        let members = group
            .entry("proxies".into())
            .or_insert_with(|| Value::Sequence(Vec::new()));
        if let Some(members) = members.as_sequence_mut() {
            members.insert(0, chain.name.as_str().into());
        }
    }
    if !generated.is_empty() {
        config.insert("proxy-groups".into(), Value::Sequence(groups));
        if let Some(proxies) = config
            .entry("proxies".into())
            .or_insert_with(|| Value::Sequence(Vec::new()))
            .as_sequence_mut()
        {
            proxies.extend(generated);
        }
    }
}
