use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    net::Ipv6Addr,
    os::windows::process::CommandExt as _,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use uuid::Uuid;
use windows_sys::Win32::{
    Networking::WinInet::{PROXY_TYPE_AUTO_PROXY_URL, PROXY_TYPE_DIRECT, PROXY_TYPE_PROXY},
    System::Threading::CREATE_NO_WINDOW,
};

use super::{pac::Pac, wininet::WinInet};
use crate::{ProxyMode, protected::ProtectedText};

#[cfg(test)]
mod tests;

const BACKUP: &str = "proxy-lease.json";
const DEFAULT_BYPASS: &str = "localhost;127.*;[::1];192.168.*;10.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;*.local;<local>";

pub(crate) fn bypass_list(custom: &str) -> Result<String> {
    ensure!(!custom.chars().any(char::is_control), "代理绕过列表包含无效字符");
    let mut list = DEFAULT_BYPASS.to_owned();
    for value in custom.split(';').map(str::trim).filter(|value| !value.is_empty()) {
        list.push(';');
        if value.parse::<Ipv6Addr>().is_ok() {
            list.push('[');
            list.push_str(value);
            list.push(']');
        } else {
            list.push_str(value);
        }
    }
    ensure!(list.len() <= 8192, "代理绕过列表过长");
    Ok(list)
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Settings {
    pub(super) flags: u32,
    pub(super) server: String,
    pub(super) bypass: String,
    pub(super) url: String,
}

impl Settings {
    pub(super) const fn active(&self) -> bool {
        self.flags & (PROXY_TYPE_PROXY | PROXY_TYPE_AUTO_PROXY_URL) != 0
    }

    const fn mode(&self) -> ProxyMode {
        if self.flags & PROXY_TYPE_AUTO_PROXY_URL != 0 {
            ProxyMode::Pac
        } else if self.flags & PROXY_TYPE_PROXY != 0 {
            ProxyMode::Manual
        } else {
            ProxyMode::Off
        }
    }
}

pub(super) trait ProxyIo: Send + Sync {
    fn read(&self) -> Result<Settings>;
    fn write(&self, settings: &Settings) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    before: Settings,
    applied: Settings,
}

impl Record {
    fn save(&self, dir: &Path) -> Result<()> {
        let data = ProtectedText::from(serde_json::to_string(self)?);
        let mut temp = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, &data)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join(BACKUP))?;
        Ok(())
    }

    fn load(dir: &Path) -> Result<Option<Self>> {
        let data = match fs::read(dir.join(BACKUP)) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let encrypted: serde_json::Value = serde_json::from_slice(&data)?;
        ensure!(encrypted.get("dpapi").is_some(), "代理备份格式无效");
        let data: ProtectedText = serde_json::from_value(encrypted)?;
        let record: Self = serde_json::from_str(&data.text)?;
        ensure!(!record.before.active() && record.applied.active(), "代理备份状态无效");
        Ok(Some(record))
    }

    fn restore(&self, io: &dyn ProxyIo, dir: &Path) -> Result<bool> {
        let current = io.read()?;
        let owned = current == self.applied;
        if owned {
            let write = io.write(&self.before);
            if io.read()? != self.before {
                write?;
                bail!("无法确认 Windows 代理是否已恢复");
            }
        }
        forget(dir)?;
        Ok(owned)
    }
}

fn forget(dir: &Path) -> Result<()> {
    match fs::remove_file(dir.join(BACKUP)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn lock(dir: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("proxy.lock"))?;
    file.lock()?;
    Ok(file)
}

fn recover(io: &dyn ProxyIo, dir: &Path, id: Option<&str>) -> Result<bool> {
    let _lock = lock(dir)?;
    if let Some(record) = Record::load(dir)?
        && id.is_none_or(|id| record.id == id)
    {
        return record.restore(io, dir);
    }
    Ok(false)
}

async fn watchdog(id: Uuid) -> Result<Child> {
    let program = std::env::current_exe()?.with_file_name(crate::service::HELPER);
    let mut child = Command::new(&program)
        .arg("--watch-proxy")
        .arg(id.to_string())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("无法启动代理恢复程序 {}", program.display()))?;
    let mut output = child.stdout.take().context("无法连接代理恢复程序")?;
    let ready = tokio::task::spawn_blocking(move || {
        let mut data = [0u8; 16];
        output.read_exact(&mut data)?;
        Ok::<_, io::Error>(data)
    });
    let reply = tokio::time::timeout(Duration::from_secs(5), ready)
        .await
        .context("代理恢复程序启动超时")???;
    ensure!(
        reply == *id.as_bytes() && child.try_wait()?.is_none(),
        "代理恢复程序未就绪"
    );
    Ok(child)
}

pub(crate) fn watch(id: &str) -> Result<()> {
    let token = Uuid::parse_str(id)?;
    io::stdout().write_all(token.as_bytes())?;
    io::stdout().flush()?;
    let mut signal = [0];
    if io::stdin().read_exact(&mut signal).is_ok() && signal == [1] {
        return Ok(());
    }
    let dir = crate::default_data_dir()?;
    if dir.join(BACKUP).exists() {
        recover(&WinInet, &dir, Some(id))?;
    }
    Ok(())
}

struct Lease {
    record: Record,
    pac: Option<Pac>,
    guard: Option<Child>,
}

impl Lease {
    fn healthy(&mut self) -> bool {
        self.pac.as_mut().is_none_or(Pac::running)
            && self
                .guard
                .as_mut()
                .is_none_or(|child| matches!(child.try_wait(), Ok(None)))
    }

    fn disarm(mut self) {
        if let Some(guard) = &mut self.guard
            && let Some(mut input) = guard.stdin.take()
        {
            let _ = input.write_all(&[1]);
        }
    }
}

pub(crate) struct ProxyController {
    io: Box<dyn ProxyIo>,
    dir: PathBuf,
    lease: Option<Lease>,
    spawn_watchdog: bool,
}

impl ProxyController {
    pub(crate) fn windows(dir: PathBuf) -> Self {
        Self {
            io: Box::new(WinInet),
            dir,
            lease: None,
            spawn_watchdog: true,
        }
    }

    pub(crate) fn mode(&self) -> ProxyMode {
        self.lease
            .as_ref()
            .map_or(ProxyMode::Off, |lease| lease.record.applied.mode())
    }

    pub(crate) fn recover(&self) -> Result<bool> {
        ensure!(self.lease.is_none(), "代理仍被当前会话占用");
        if !self.dir.join(BACKUP).try_exists()? {
            return Ok(false);
        }
        recover(self.io.as_ref(), &self.dir, None)
    }

    pub(crate) fn available(&self) -> Result<()> {
        let actual = self.io.read()?;
        if let Some(lease) = &self.lease {
            ensure!(actual == lease.record.applied, "系统代理已被其他程序更改");
        } else {
            ensure!(!actual.active(), "Windows 正在使用其他代理或 PAC，未覆盖现有设置");
        }
        Ok(())
    }

    pub(crate) async fn acquire(&mut self, mode: ProxyMode, port: u16, bypass: &str) -> Result<()> {
        ensure!(self.lease.is_none(), "请先释放当前代理");
        ensure!(mode != ProxyMode::Off && port != 0, "请先开启本机混合端口");
        let bypass = bypass_list(bypass)?;
        let pac = if mode == ProxyMode::Pac {
            Some(Pac::start(port, &bypass).await?)
        } else {
            None
        };
        let applied = if let Some(pac) = &pac {
            Settings {
                flags: PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL,
                url: pac.url.clone(),
                ..Settings::default()
            }
        } else {
            Settings {
                flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
                server: format!("127.0.0.1:{port}"),
                bypass,
                ..Settings::default()
            }
        };
        let _lock = lock(&self.dir)?;
        ensure!(!self.dir.join(BACKUP).try_exists()?, "上次的代理设置尚未恢复");
        let before = self.io.read()?;
        ensure!(!before.active(), "系统代理或 PAC 已被占用");
        let id = Uuid::new_v4();
        let guard = if self.spawn_watchdog {
            let guard = watchdog(id).await?;
            super::check_clients()?;
            Some(guard)
        } else {
            None
        };
        let record = Record {
            id: id.to_string(),
            before,
            applied,
        };
        record.save(&self.dir)?;
        if self.io.read()? != record.before {
            forget(&self.dir)?;
            bail!("Windows 代理已更改，取消接管");
        }
        let write = self.io.write(&record.applied).and_then(|()| {
            ensure!(self.io.read()? == record.applied, "无法确认 Windows 代理设置");
            Ok(())
        });
        if let Err(error) = write {
            record
                .restore(self.io.as_ref(), &self.dir)
                .with_context(|| format!("{error:#}，恢复原代理失败"))?;
            return Err(error);
        }
        self.lease = Some(Lease { record, pac, guard });
        Ok(())
    }

    pub(crate) fn release(&mut self) -> Result<bool> {
        let Some(lease) = &self.lease else {
            return self.recover();
        };
        let _lock = lock(&self.dir)?;
        let owned = lease.record.restore(self.io.as_ref(), &self.dir)?;
        if let Some(old) = self.lease.take() {
            old.disarm();
        }
        Ok(owned)
    }

    pub(crate) fn verify(&mut self) -> Result<()> {
        if let Some(lease) = &mut self.lease {
            if !lease.healthy() {
                self.release()?;
                bail!("本地代理保护进程或 PAC 服务已停止，已释放系统代理");
            }
            if self.io.read()? != lease.record.applied {
                self.release()?;
                bail!("系统代理已被外部修改，已停止接管");
            }
        }
        Ok(())
    }
}
