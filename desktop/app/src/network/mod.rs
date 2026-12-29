pub(crate) mod lan;
mod pac;
pub(crate) mod proxy;
pub(crate) mod tun;
mod wininet;

use std::{
    io,
    os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    path::PathBuf,
    ptr,
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use crate::{LanInterface, NetworkState, ProxyMode, ServiceAction, ServiceStatus, model::NetworkSettings, service};
use proxy::ProxyController;

pub(crate) fn elevated() -> io::Result<bool> {
    let mut token = ptr::null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: The token handle is owned on success. Both output arguments have the requested size.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            handle.as_raw_handle(),
            TokenElevation,
            ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(elevation.TokenIsElevated != 0)
}

fn conflict_process(name: &str) -> bool {
    ["clash-verge.exe", "verge-mihomo.exe", "verge-mihomo-alpha.exe"]
        .iter()
        .any(|other| name.eq_ignore_ascii_case(other))
}

pub(crate) fn check_clients() -> Result<()> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: The snapshot handle is owned. Both enumeration calls write into the initialized entry.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error()).context("无法检查其他代理客户端");
        }
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut more = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while more != 0 {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            ensure!(!conflict_process(&name), "Clash Verge 正在运行，已暂停接管系统网络");
            more = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(error).context("无法检查其他代理客户端");
        }
    }
    Ok(())
}

pub(crate) trait Platform: Send + Sync {
    fn interfaces(&self) -> Result<Vec<LanInterface>>;
    fn check_clients(&self) -> Result<()>;
    fn status(&self) -> ServiceStatus;
    fn endpoint(&self) -> Result<service::Endpoint>;
    fn manage(&self, action: ServiceAction) -> Result<()>;
}

struct Windows;

impl Platform for Windows {
    fn interfaces(&self) -> Result<Vec<LanInterface>> {
        lan::interfaces()
    }

    fn check_clients(&self) -> Result<()> {
        check_clients()
    }
    fn status(&self) -> ServiceStatus {
        service::status()
    }
    fn endpoint(&self) -> Result<service::Endpoint> {
        service::endpoint()
    }
    fn manage(&self, action: ServiceAction) -> Result<()> {
        service::manage(action)
    }
}

#[derive(Default)]
pub(crate) struct Network {
    platform: Option<Arc<dyn Platform>>,
    proxy: Option<ProxyController>,
    pub(crate) state: NetworkState,
}

impl Network {
    pub(crate) fn windows(dir: PathBuf) -> Self {
        Self {
            platform: Some(Arc::new(Windows)),
            proxy: Some(ProxyController::windows(dir)),
            state: NetworkState {
                elevated: elevated().unwrap_or(false),
                ..Default::default()
            },
        }
    }

    pub(crate) fn snapshot(&self, settings: &NetworkSettings) -> NetworkState {
        NetworkState {
            proxy: self.mode(),
            bypass: settings.bypass.clone(),
            stack: settings.stack,
            routing: settings.routing.clone(),
            resume: settings.resume,
            ..self.state.clone()
        }
    }

    pub(crate) fn mode(&self) -> ProxyMode {
        self.proxy.as_ref().map_or(ProxyMode::Off, ProxyController::mode)
    }

    pub(crate) fn platform(&self) -> Result<&Arc<dyn Platform>> {
        self.platform.as_ref().context("隔离模式已禁用 Windows 网络和服务操作")
    }

    fn available(&self) -> Result<()> {
        self.platform()?.check_clients()?;
        let proxy = self.proxy.as_ref().context("隔离模式")?;
        proxy.available()
    }

    pub(crate) fn inspect(&mut self) {
        if let Some(platform) = &self.platform {
            let interfaces = platform.interfaces();
            self.state.lan_error = interfaces.as_ref().err().map(|error| format!("{error:#}"));
            self.state.interfaces = Arc::new(interfaces.unwrap_or_default());
            self.state.service = platform.status();
            self.state.conflict = self.available().err().map(|error| format!("{error:#}"));
        }
    }

    pub(crate) fn initialize(&mut self, settings: &mut NetworkSettings) {
        if let Some(proxy) = &self.proxy {
            self.state.notice = match proxy.recover() {
                Ok(true) => Some("上次未正常退出，已恢复之前的 Windows 代理设置".into()),
                Ok(false) => None,
                Err(error) => Some(format!("恢复 Windows 代理失败。{error:#}")),
            };
            self.inspect();
        }
        if !settings.resume || self.proxy.is_none() || self.state.conflict.is_some() {
            settings.disconnect();
        }
        if settings.service && self.state.service != ServiceStatus::Running {
            if self.proxy.is_some() {
                self.state.notice = Some("独立服务不可用，已切换为本地内核，系统代理和 TUN 均已关闭".into());
            }
            settings.service = false;
            settings.disconnect();
        }
        if settings.tun && !settings.service && !self.state.elevated {
            settings.tun = false;
            self.state.notice = Some("未恢复 TUN，请启用服务模式或以管理员身份运行".into());
        }
    }

    pub(crate) fn preflight(&self, settings: &NetworkSettings) -> Result<()> {
        if let Some(lan) = &settings.lan {
            lan.ensure_available(&self.platform()?.interfaces()?)?;
        }
        if settings.service {
            ensure!(
                self.platform()?.status() == ServiceStatus::Running,
                "请先安装并启动独立服务"
            );
        }
        if settings.manages_system() {
            self.available()?;
        }
        if settings.tun {
            ensure!(
                settings.service || self.state.elevated,
                "请先启用服务模式或以管理员身份运行"
            );
            if !self.state.tun {
                tun::check_device()?;
            }
        }
        Ok(())
    }

    pub(crate) async fn apply_proxy(&mut self, settings: &NetworkSettings, port: u16) -> Result<()> {
        self.release_proxy()?;
        if settings.proxy != ProxyMode::Off {
            self.available()?;
            let proxy = self.proxy.as_mut().context("隔离模式")?;
            proxy.acquire(settings.proxy, port, &settings.bypass).await?;
        }
        Ok(())
    }

    pub(crate) fn release_proxy(&mut self) -> Result<()> {
        if let Some(proxy) = &mut self.proxy {
            proxy.release()?;
        }
        Ok(())
    }

    pub(crate) fn verify(&mut self) -> Result<()> {
        if let Some(proxy) = &mut self.proxy {
            proxy.verify()?;
        }
        self.available()
    }
}

impl NetworkSettings {
    pub(crate) fn disconnect(&mut self) {
        self.lan = None;
        self.tun = false;
        self.proxy = ProxyMode::Off;
    }

    pub(crate) fn active(&self) -> bool {
        self.lan.is_some() || self.manages_system()
    }

    pub(crate) fn manages_system(&self) -> bool {
        self.tun || self.proxy != ProxyMode::Off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_processes_block_takeover_but_our_processes_do_not() {
        assert!(conflict_process("Clash-Verge.exe"));
        assert!(conflict_process("verge-mihomo.exe"));
        assert!(conflict_process("verge-mihomo-alpha.exe"));
        assert!(!conflict_process("clash-verge-gpui.exe"));
        assert!(!conflict_process("verge-gpui-core.exe"));
    }
}
