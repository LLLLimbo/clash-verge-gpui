use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt as _,
    path::{Path, PathBuf},
    ptr,
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use tokio::{runtime::Builder, sync::oneshot};
use windows_service::{
    define_windows_service,
    service::{
        Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::ERROR_SERVICE_DOES_NOT_EXIST,
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

use super::{BINARY, DISPLAY, HELPER, NAME, broker::Broker, ipc, verify_core};
use crate::{Options, ServiceStatus as State, core::user_sid};

pub(super) fn directory() -> Result<PathBuf> {
    let mut path = ptr::null_mut();
    // SAFETY: The known folder API returns a NUL-terminated task allocation on success.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, ptr::null_mut(), &mut path);
        ensure!(hr >= 0 && !path.is_null(), "无法定位 Program Files ({hr:#x})");
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        let root = OsString::from_wide(std::slice::from_raw_parts(path, len));
        CoTaskMemFree(path.cast());
        Ok(PathBuf::from(root).join(DISPLAY))
    }
}

fn expected_command(path: &Path, command: &Path, owner: &str) -> bool {
    let Some(file) = path.to_str() else { return false };
    let Some(actual) = command.to_str() else { return false };
    let quoted = format!("\"{file}\" --serve {owner}");
    actual == quoted || (!file.contains(' ') && actual == format!("{file} --serve {owner}"))
}

pub(super) fn owned(service: &Service, owner: &str) -> Result<bool> {
    let config = service.query_config()?;
    Ok(config.display_name == DISPLAY
        && config.service_type == ServiceType::OWN_PROCESS
        && config
            .account_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("LocalSystem"))
        && expected_command(&directory()?.join(HELPER), &config.executable_path, owner))
}

pub(super) fn open(manager: &ServiceManager, access: ServiceAccess) -> Result<Option<Service>> {
    let rights = access | ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS;
    match manager.open_service(NAME, rights) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn inspect() -> Result<(State, Option<u32>)> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let Some(service) = open(&manager, ServiceAccess::empty())? else {
        return Ok((State::Missing, None));
    };
    if !owned(&service, &user_sid()?)? {
        return Ok((State::Incompatible, None));
    }
    let status = service.query_status()?;
    Ok(match status.current_state {
        ServiceState::Running => (State::Running, status.process_id.filter(|pid| *pid != 0)),
        ServiceState::Stopped => (State::Stopped, None),
        _ => (State::Pending, None),
    })
}

pub(super) fn dispatch() -> Result<()> {
    service_dispatcher::start(NAME, service_entry)?;
    Ok(())
}

define_windows_service!(service_entry, main);

fn report(handle: ServiceStatusHandle, state: ServiceState, error: u32) -> Result<()> {
    let pending = matches!(state, ServiceState::StartPending | ServiceState::StopPending);
    handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(error),
        checkpoint: u32::from(pending),
        wait_hint: if pending {
            Duration::from_secs(20)
        } else {
            Duration::ZERO
        },
        process_id: None,
    })?;
    Ok(())
}

fn main(_arguments: Vec<OsString>) {
    let (send, recv) = oneshot::channel();
    let mut stop = Some(send);
    let listener = move |event| match event {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            if let Some(signal) = stop.take() {
                let _ = signal.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(handle) = service_control_handler::register(NAME, listener) else {
        return;
    };
    let result = run(handle, recv);
    let _ = report(handle, ServiceState::Stopped, u32::from(result.is_err()));
}

fn run(handle: ServiceStatusHandle, recv: oneshot::Receiver<()>) -> Result<()> {
    report(handle, ServiceState::StartPending, 0)?;
    let root = directory()?;
    ensure!(
        std::env::current_exe()? == root.join(HELPER) && user_sid()? == "S-1-5-18",
        "Invalid service identity"
    );
    let owner = std::env::args().nth(2).context("Missing owner")?;
    let binary = root.join(BINARY);
    verify_core(&binary)?;
    let data = tempfile::Builder::new().prefix("engine-").tempdir_in(&root)?;
    let options = Options {
        binary,
        data_dir: data.path().to_owned(),
    };
    Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async {
            let broker = Broker::new(ipc::CONTROL.into(), owner, options, true)?;
            report(handle, ServiceState::Running, 0)?;
            let (send, stop) = oneshot::channel();
            let task = broker.serve(stop);
            tokio::pin!(task);
            tokio::select! {
                done = &mut task => done,
                _ = recv => {
                    report(handle, ServiceState::StopPending, 0)?;
                    let _ = send.send(());
                    task.await
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::expected_command;
    use std::path::Path;

    #[test]
    fn service_identity_includes_full_path_and_owner() {
        let binary = Path::new(r"C:\Program Files\Clash Verge GPUI Service\verge-gpui-service.exe");
        let command =
            Path::new(r#""C:\Program Files\Clash Verge GPUI Service\verge-gpui-service.exe" --serve S-1-5-21-1"#);
        assert!(expected_command(binary, command, "S-1-5-21-1"));
        assert!(!expected_command(binary, command, "S-1-5-21-11"));
        assert!(!expected_command(
            Path::new("verge-gpui-service.exe"),
            command,
            "S-1-5-21-1"
        ));
    }
}
