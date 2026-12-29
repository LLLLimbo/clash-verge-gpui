use std::{
    io,
    net::SocketAddrV4,
    num::NonZeroUsize,
    os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    process::Stdio,
    ptr,
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use clash_verge_task::retry::{RetryError, RetryPolicy, retry};
use serde::Deserialize;
use serde_yaml_ng::Mapping;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncRead, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdin, Command},
    sync::watch,
    task::JoinSet,
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken},
    },
};

use crate::{Options, pipe::Pipe, service};

pub(crate) fn user_sid() -> io::Result<String> {
    let mut handle = ptr::null_mut();
    // SAFETY: The token is an owned handle. The aligned buffer backs TOKEN_USER and its SID until conversion.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(handle);
        let mut size = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, ptr::null_mut(), 0, &mut size);
        if size < size_of::<TOKEN_USER>() as u32 {
            return Err(io::Error::last_os_error());
        }
        let mut data = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let user = &*data.as_ptr().cast::<TOKEN_USER>();
        let mut text = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = (0..).take_while(|i| *text.add(*i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

fn guard(child: &Child) -> Result<OwnedHandle> {
    let process = child.raw_handle().context("Mihomo already exited")?;
    // SAFETY: The child handle remains borrowed and live. The job owns its new handle and the limit structure is initialized.
    unsafe {
        let raw = CreateJobObjectW(ptr::null(), ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error()).context("CreateJobObjectW");
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, process) == 0
        {
            return Err(io::Error::last_os_error()).context("Could not protect the Mihomo process");
        }
        Ok(job)
    }
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

pub(crate) struct Core {
    pub(crate) pipe: Pipe,
    pub(crate) version: String,
    process: Process,
}

enum Process {
    Local(Box<Local>),
    Hosted(service::Lease),
}

struct Local {
    child: Child,
    _job: OwnedHandle,
    _readers: JoinSet<()>,
    output: watch::Receiver<String>,
}

async fn drain(input: impl AsyncRead + Unpin + Send, last: watch::Sender<String>) {
    let mut lines = BufReader::new(input).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if !line.is_empty() {
            last.send_replace(line.chars().take(512).collect());
        }
    }
}

fn command(options: &Options) -> Command {
    let mut command = Command::new(&options.binary);
    let home = dunce::simplified(&options.data_dir);
    command.env_clear();
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .current_dir(home)
        .arg("-d")
        .arg(home)
        .args(["-f", "-"])
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

async fn write_config(mut input: ChildStdin, config: &Mapping) -> io::Result<()> {
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(config)?);
    input.write_all(&bytes).await
}

impl Core {
    pub(crate) const fn hosted(pipe: Pipe, version: String, lease: service::Lease) -> Self {
        Self {
            pipe,
            version,
            process: Process::Hosted(lease),
        }
    }

    pub(crate) async fn validate(options: &Options, config: &Mapping) -> Result<()> {
        let mut child = command(options).arg("-t").spawn()?;
        let _job = guard(&child)?;
        let input = child.stdin.take().context("Missing stdin")?;
        let (_, result) = timeout(Duration::from_secs(15), async {
            tokio::try_join!(write_config(input, config), child.wait_with_output())
        })
        .await??;
        if !result.status.success() {
            let log = String::from_utf8_lossy(&result.stdout);
            let message = log
                .lines()
                .find(|line| line.contains("level=error") || line.contains("level=fatal"))
                .or_else(|| log.lines().last())
                .unwrap_or("Invalid configuration");
            if message.contains("can't initial GeoIP") || message.contains("can't remove invalid MMDB") {
                bail!("无法加载 GeoIP 数据库，请完全退出并重启程序以修复，再重试导入");
            }
            if message.contains("can't initial GeoSite") || message.contains("can't initial ASN") {
                bail!("地理规则数据库不可用，请完全退出并重启程序以修复，再重试导入");
            }
            let detail = message
                .split_once(" msg=")
                .and_then(|(_, body)| serde_json::from_str::<String>(body).ok());
            bail!(
                "{}",
                detail
                    .as_deref()
                    .unwrap_or(message)
                    .chars()
                    .take(512)
                    .collect::<String>()
            );
        }
        Ok(())
    }

    pub(crate) async fn launch(options: &Options, config: &Mapping, lan: Option<SocketAddrV4>) -> Result<Self> {
        let name = Pipe::unique_name();
        let sid = user_sid()?;
        let mut child = command(options)
            .arg("-ext-ctl-pipe")
            .arg(&name)
            .env(
                "LISTEN_NAMEDPIPE_SDDL",
                format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GA;;;BA)"),
            )
            .spawn()
            .with_context(|| format!("Cannot start {}", options.binary.display()))?;
        let job = guard(&child)?;
        let mut readers = JoinSet::new();
        let (sender, output) = watch::channel(String::new());
        readers.spawn(drain(child.stdout.take().context("Missing stdout")?, sender.clone()));
        readers.spawn(drain(child.stderr.take().context("Missing stderr")?, sender));
        let input = child.stdin.take().context("Missing stdin")?;
        timeout(Duration::from_secs(10), write_config(input, config)).await??;
        let pipe = Pipe::new(name, child.id().context("Mihomo already exited")?, false);
        let mut local = Box::new(Local {
            child,
            _job: job,
            _readers: readers,
            output,
        });
        let version = local.wait_ready(&pipe, lan).await?;
        Ok(Self {
            pipe,
            version,
            process: Process::Local(local),
        })
    }

    pub(crate) fn check(&mut self) -> Result<()> {
        match &mut self.process {
            Process::Local(local) => local.check(),
            Process::Hosted(lease) => lease.check(),
        }
    }

    pub(crate) async fn stop(self) -> Result<()> {
        match self.process {
            Process::Local(mut local) => {
                if local.child.try_wait()?.is_none() {
                    local.child.kill().await?;
                }
                Ok(())
            }
            Process::Hosted(lease) => lease.stop().await,
        }
    }
}

impl Local {
    async fn wait_ready(&mut self, pipe: &Pipe, lan: Option<SocketAddrV4>) -> Result<String> {
        let pid = self.child.id().context("Mihomo already exited")?;
        let policy = RetryPolicy::fixed(
            NonZeroUsize::new(60).expect("positive attempts"),
            Duration::from_millis(100),
        );
        let ready = retry(policy, |_| async {
            let version = pipe.get::<Version>("/version").await.map_err(RetryError::Retry)?;
            if let Some(endpoint) = lan {
                crate::network::lan::confirm_listener(pid, endpoint).map_err(RetryError::Retry)?;
            }
            Ok(version)
        });
        tokio::select! {
            status = self.child.wait() => {
                bail!("Mihomo exited ({}) {}", status?, *self.output.borrow());
            }
            version = timeout(Duration::from_secs(10), ready) => {
                Ok(version.context("Mihomo startup timed out")??.version)
            }
        }
    }

    fn check(&mut self) -> Result<()> {
        let status = self.child.try_wait()?;
        ensure!(
            status.is_none(),
            "Mihomo exited unexpectedly. {}",
            *self.output.borrow()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires MIHOMO_TEST_BINARY and bundled databases"]
    async fn geoip_rules_validate_with_a_canonical_windows_directory() -> Result<()> {
        let dir = tempfile::Builder::new().prefix("GPUI 配置 ").tempdir()?;
        let mut options = Options {
            binary: std::env::var_os("MIHOMO_TEST_BINARY").context("Missing core")?.into(),
            data_dir: dir.path().to_owned(),
        };
        std::fs::copy(
            options.binary.with_file_name("Country.mmdb"),
            dir.path().join("Country.mmdb"),
        )?;
        let config = serde_yaml_ng::from_str(
            "geox-url: {mmdb: 'http://127.0.0.1:0/unused'}\nrules: ['GEOIP,CN,DIRECT,no-resolve','MATCH,DIRECT']",
        )?;
        Core::validate(&options, &config).await.context("regular directory")?;
        options.data_dir = dir.path().canonicalize()?;
        Core::validate(&options, &config).await.context("canonical directory")
    }
}
