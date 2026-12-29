mod broker;
mod ipc;
mod maintenance;
mod rpc;
mod scm;
#[cfg(test)]
pub(crate) use broker::Broker;

use anyhow::{Context as _, Result, ensure};

use crate::{
    ServiceAction, ServiceStatus,
    assets::verify_core,
    core::{Core, user_sid},
    network,
    profile::Config,
};
pub(crate) use ipc::Lease;
pub(crate) use rpc::{request, subscribe};

pub(crate) const HELPER: &str = "verge-gpui-service.exe";
pub(crate) const BINARY: &str = "verge-gpui-core.exe";
const NAME: &str = "ClashVergeGPUIService";
const DISPLAY: &str = "Clash Verge GPUI Service";
const ACTIONS: [(&str, ServiceAction); 5] = [
    ("--install", ServiceAction::Install),
    ("--start", ServiceAction::Start),
    ("--stop", ServiceAction::Stop),
    ("--repair", ServiceAction::Repair),
    ("--uninstall", ServiceAction::Uninstall),
];

pub(crate) fn status() -> ServiceStatus {
    scm::inspect().map_or(ServiceStatus::Unavailable, |(status, _)| status)
}

pub(crate) struct Endpoint {
    pub(crate) name: String,
    pub(crate) pid: u32,
}

pub(crate) fn endpoint() -> Result<Endpoint> {
    let (status, pid) = scm::inspect()?;
    ensure!(status == ServiceStatus::Running, "独立服务尚未运行");
    Ok(Endpoint {
        name: ipc::CONTROL.into(),
        pid: pid.context("无法确认服务进程")?,
    })
}

impl Endpoint {
    pub(crate) async fn launch(&self, config: &Config, port: u16, lan: Option<crate::LanInterface>) -> Result<Core> {
        let request = ipc::Launch {
            runtime: config.runtime.clone(),
            port,
            lan,
            tun: config.tun.clone(),
        };
        ipc::connect(&self.name, self.pid, request).await
    }
}

pub(crate) fn manage(action: ServiceAction) -> Result<()> {
    match (status(), action) {
        (ServiceStatus::Missing, ServiceAction::Install)
        | (ServiceStatus::Stopped, ServiceAction::Start)
        | (ServiceStatus::Running, ServiceAction::Stop)
        | (ServiceStatus::Stopped | ServiceStatus::Running, ServiceAction::Repair | ServiceAction::Uninstall) => {}
        _ => anyhow::bail!("服务状态已改变或不属于当前用户，请刷新后重试"),
    }
    if matches!(action, ServiceAction::Install | ServiceAction::Repair) {
        verify_core(&std::env::current_exe()?.with_file_name(BINARY))?;
    }
    let (verb, _) = ACTIONS
        .iter()
        .find(|(_, command)| *command == action)
        .context("Unknown service action")?;
    maintenance::elevate(verb, &user_sid()?)?;
    let expected = match action {
        ServiceAction::Stop => ServiceStatus::Stopped,
        ServiceAction::Uninstall => ServiceStatus::Missing,
        _ => ServiceStatus::Running,
    };
    ensure!(status() == expected, "未能确认服务操作，请刷新状态");
    Ok(())
}

pub fn run_helper() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [command] = args.as_slice() {
        return match command.as_str() {
            "--query-owned" => {
                ensure!(
                    matches!(status(), ServiceStatus::Stopped | ServiceStatus::Running),
                    "No service for this user"
                );
                Ok(())
            }
            "--uninstall-owned" => manage(ServiceAction::Uninstall),
            _ => anyhow::bail!("Unknown command"),
        };
    }
    let [command, value] = args.as_slice() else {
        anyhow::bail!("Expected a command and an identifier")
    };
    if command == "--watch-proxy" {
        return network::proxy::watch(value);
    }
    if command == "--serve" {
        return scm::dispatch();
    }
    ensure!(network::elevated()?, "需要管理员权限");
    let (_, action) = ACTIONS
        .iter()
        .find(|(name, _)| name == command)
        .context("Unknown command")?;
    maintenance::apply(*action, value)
}
