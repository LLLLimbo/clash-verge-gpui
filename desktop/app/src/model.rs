use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    net::IpAddr,
    path::PathBuf,
    sync::Arc,
};

use clash_verge_profile::ProxyChain;
use clash_verge_proxy_view::ProxyViewV1;
use serde::{Deserialize, Serialize};

use crate::DelayReport;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Rule,
    Global,
    Direct,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Activity {
    #[default]
    Hidden,
    Sidebar,
    Dashboard,
    Connections,
    Logs,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    Off,
    Manual,
    Pac,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunStack {
    #[default]
    Mixed,
    System,
    Gvisor,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DnsMode {
    #[default]
    FakeIp,
    RedirHost,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsSettings {
    pub mode: DnsMode,
    pub servers: Vec<IpAddr>,
}

impl Default for DnsSettings {
    fn default() -> Self {
        Self {
            mode: DnsMode::FakeIp,
            servers: vec![[223, 5, 5, 5].into(), [1, 1, 1, 1].into()],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TunRouting {
    pub mtu: u16,
    pub strict: bool,
    pub excluded: Vec<ipnet::IpNet>,
}

impl Default for TunRouting {
    fn default() -> Self {
        Self {
            mtu: 1500,
            strict: false,
            excluded: Vec::new(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TunConfig {
    pub(crate) stack: TunStack,
    pub(crate) routing: TunRouting,
    pub(crate) dns: DnsSettings,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ServiceStatus {
    #[default]
    Isolated,
    Missing,
    Stopped,
    Running,
    Pending,
    Incompatible,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceAction {
    Install,
    Start,
    Stop,
    Repair,
    Uninstall,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NetworkSettings {
    pub(crate) proxy: ProxyMode,
    #[serde(skip)]
    pub(crate) lan: Option<LanInterface>,
    pub(crate) tun: bool,
    pub(crate) service: bool,
    pub(crate) stack: TunStack,
    pub(crate) routing: TunRouting,
    pub(crate) bypass: String,
    pub(crate) resume: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanInterface {
    pub name: String,
    pub address: ipnet::Ipv4Net,
    pub(crate) luid: u64,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct NetworkState {
    pub proxy: ProxyMode,
    pub lan: Option<LanInterface>,
    pub interfaces: Arc<Vec<LanInterface>>,
    pub lan_error: Option<String>,
    pub tun: bool,
    pub service_mode: bool,
    pub service: ServiceStatus,
    pub elevated: bool,
    pub stack: TunStack,
    pub routing: TunRouting,
    pub dns: DnsSettings,
    pub bypass: String,
    pub resume: bool,
    pub conflict: Option<String>,
    pub notice: Option<String>,
}

impl NetworkState {
    pub fn can_take_over(&self) -> bool {
        self.service != ServiceStatus::Isolated && self.conflict.is_none()
    }

    pub fn can_tun(&self) -> bool {
        self.can_take_over() && (self.elevated || self.service_mode)
    }
}

#[derive(Clone)]
pub enum ChainAction {
    Connect(Vec<String>),
    Disconnect,
    Delete,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MenuIcons {
    #[default]
    Classic,
    Monochrome,
    Colorful,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum NodeSort {
    #[default]
    Default,
    Delay,
    Name,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub follow_system: bool,
    pub table: bool,
    pub columns: [bool; 12],
    pub column_order: [u8; 12],
    pub node_sort: NodeSort,
    pub node_columns: u8,
    pub node_details: bool,
    pub collapsed: bool,
    pub icons: MenuIcons,
    pub group_icons: bool,
    pub order: [u8; 8],
    pub home: [bool; 9],
    pub graph: bool,
    pub memory: bool,
    pub smooth: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            follow_system: false,
            table: false,
            columns: [true; 12],
            column_order: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            node_sort: NodeSort::Default,
            node_columns: 0,
            node_details: true,
            collapsed: false,
            icons: MenuIcons::Classic,
            group_icons: true,
            order: [0, 1, 2, 3, 4, 5, 6, 7],
            home: [true; 9],
            graph: true,
            memory: true,
            smooth: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProfileSummary {
    pub host: Option<String>,
    pub description: Option<Arc<str>>,
    pub updated: Option<u64>,
    pub usage: Option<Usage>,
}

#[derive(Clone, Default)]
pub struct ProfileInput {
    pub index: Option<usize>,
    pub name: String,
    pub description: String,
    pub url: Option<String>,
}

#[derive(Clone)]
pub enum Command {
    Refresh,
    SetMode(Mode),
    SetPort(u16),
    SetLan(Option<LanInterface>),
    SetSystemProxy(ProxyMode),
    SetBypass(String),
    SetTun(bool),
    SetTunStack(TunStack),
    SetTunRouting(TunRouting),
    SetTunDns(DnsSettings),
    SetServiceMode(bool),
    ManageService(ServiceAction),
    ResumeNetwork(bool),
    InspectNetwork,
    SetDark(bool),
    SetLayout(Layout),
    SetHomeGroup(String),
    SetShortcut(bool),
    FollowParent(bool),
    ClosePrevious(bool),
    Select { group: String, node: Option<String> },
    MeasureDelay { group: String, filter: String, url: String },
    MeasureNode { group: String, node: String, url: String },
    CancelDelay,
    Check(crate::Check),
    CancelCheck,
    SetChain { group: String, action: ChainAction },
    SaveProfile(String),
    NewProfile(String),
    ConfigureProfile(ProfileInput),
    MoveProfile { from: usize, to: usize },
    ImportFile(PathBuf),
    Subscribe(String),
    UpdateSubscription,
    UpdateSubscriptions(Vec<usize>),
    ActivateProfile(usize),
    RemoveProfile(usize),
    RemoveProfiles(Vec<usize>),
    CloseConnection(Option<String>),
    ClearLogs,
    ClearClosed,
    Restart,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    Starting,
    Running,
    Stopped,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Traffic {
    #[serde(skip, default = "sample_time")]
    pub time: u64,
    pub up: u64,
    pub down: u64,
    pub up_total: u64,
    pub down_total: u64,
}

impl Traffic {
    pub const HISTORY_SECONDS: usize = 600;
}

fn sample_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Deserialize)]
pub struct LogEntry {
    #[serde(skip, default = "sample_time")]
    pub time: u64,
    #[serde(rename = "type")]
    pub level: String,
    pub payload: String,
}

#[derive(Debug, Deserialize)]
pub struct Rule {
    #[serde(rename = "type")]
    pub kind: String,
    pub payload: String,
    pub proxy: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub metadata: Metadata,
    #[serde(default)]
    pub rule_payload: String,
    #[serde(skip)]
    pub upload_speed: u64,
    #[serde(skip)]
    pub download_speed: u64,
    pub upload: u64,
    pub download: u64,
    pub chains: Vec<String>,
    pub rule: String,
    pub start: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Metadata {
    pub host: String,
    #[serde(rename = "destinationIP")]
    pub destination_ip: String,
    pub remote_destination: String,
    pub destination_port: String,
    #[serde(rename = "sourceIP")]
    pub source_ip: String,
    pub source_port: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub process_path: String,
    pub network: String,
    pub process: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Usage {
    pub used: u64,
    pub total: u64,
    pub expire: u64,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub generation: u64,
    pub status: Status,
    pub version: String,
    pub mode: Mode,
    pub mixed_port: u16,
    pub network: NetworkState,
    pub dark: bool,
    pub layout: Layout,
    pub home_group: String,
    pub shortcut: bool,
    pub follow_parent: bool,
    pub close_previous: bool,
    pub view: Option<Arc<ProxyViewV1>>,
    pub delay: Option<Arc<DelayReport>>,
    pub diagnostics: Arc<crate::Diagnostics>,
    pub chains: Arc<BTreeMap<String, ProxyChain>>,
    pub chain_nodes: Arc<HashSet<String>>,
    pub rules: Arc<Vec<Rule>>,
    pub profiles: Arc<Vec<String>>,
    pub profile_info: Arc<Vec<ProfileSummary>>,
    pub subscribed: bool,
    pub usage: Option<Usage>,
    pub active: usize,
    pub source: Arc<str>,
    pub config: Option<Arc<crate::RuntimeConfig>>,
    pub excluded: Arc<Vec<String>>,
    pub traffic: Arc<VecDeque<Traffic>>,
    pub upload: u64,
    pub download: u64,
    pub memory: u64,
    pub connection_count: usize,
    pub connections: Arc<Vec<Arc<Connection>>>,
    pub closed: VecDeque<Arc<Connection>>,
    pub logs: VecDeque<Arc<LogEntry>>,
    pub error: Option<String>,
    pub stream_error: Option<String>,
}
