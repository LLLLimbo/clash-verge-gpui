#![cfg(windows)]

mod assets;
mod client;
mod core;
mod delay;
mod diagnostics;
mod feed;
mod icons;
mod model;
mod network;
mod pipe;
mod profile;
mod protected;
mod proxies;
mod service;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

pub use client::{Client, Options, Session};
pub use delay::DelayReport;
pub use diagnostics::{Check, Diagnostics, IpInfo, SITES};
pub use model::{
    Activity, ChainAction, Command, Connection, DnsMode, DnsSettings, LanInterface, Layout, LogEntry, MenuIcons, Mode,
    NetworkState, NodeSort, ProfileInput, ProfileSummary, ProxyMode, Rule, ServiceAction, ServiceStatus, Snapshot,
    Status, Traffic, TunRouting, TunStack, Usage,
};
pub use profile::{Config as RuntimeConfig, DEFAULT_PROFILE};
pub use proxies::{can_select, group, member_name};
pub use service::run_helper;

pub const DEFAULT_PORT: u16 = 17897;

pub fn default_data_dir() -> anyhow::Result<std::path::PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA is missing"))?;
    Ok(std::path::PathBuf::from(root).join("Clash Verge GPUI"))
}
