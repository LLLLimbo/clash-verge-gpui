use std::{
    ffi::OsString,
    fs, io,
    os::windows::{
        ffi::OsStrExt as _,
        fs::MetadataExt as _,
        io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    },
    path::Path,
    ptr, thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use tempfile::NamedTempFile;
use windows_service::{
    service::{Service, ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState, ServiceType},
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, LocalFree, WAIT_OBJECT_0},
    Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, SDDL_REVISION_1,
        },
        LookupAccountSidW, SECURITY_ATTRIBUTES, SidTypeUser,
    },
    Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT},
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Threading::{GetExitCodeProcess, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

use super::{BINARY, DISPLAY, HELPER, NAME, scm, verify_core};
use crate::{
    ServiceAction,
    assets::{databases, stage},
};

pub(super) fn elevate(verb: &str, owner: &str) -> Result<()> {
    let program = std::env::current_exe()?.with_file_name(HELPER);
    ensure!(program.is_file(), "找不到独立服务程序，请重新解压完整安装包");
    let file: Vec<_> = program.as_os_str().encode_wide().chain([0]).collect();
    let params: Vec<_> = format!("{verb} {owner}").encode_utf16().chain([0]).collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: All NUL-terminated strings outlive the synchronous shell request. Successful COM
    // initialization and the returned owned process handle are each balanced exactly once.
    unsafe {
        let hr = CoInitializeEx(ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let result = ShellExecuteExW(&mut request);
        let error = io::Error::last_os_error();
        if hr >= 0 {
            CoUninitialize();
        }
        if result == 0 {
            ensure!(error.raw_os_error() != Some(ERROR_CANCELLED as i32), "已取消管理员授权");
            return Err(error).context("无法启动独立服务管理程序");
        }
        let raw = request.hProcess;
        ensure!(!raw.is_null(), "无法确认服务管理进程");
        let process = OwnedHandle::from_raw_handle(raw);
        ensure!(
            WaitForSingleObject(process.as_raw_handle(), 90_000) == WAIT_OBJECT_0,
            "等待服务管理程序超时"
        );
        let mut code = 0;
        if GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(code == 0, "服务操作失败。{}", io::Error::from_raw_os_error(code as i32));
    }
    Ok(())
}

fn validate_user(owner: &str) -> Result<()> {
    ensure!(
        owner.starts_with("S-1-") && owner[4..].chars().all(|ch| ch.is_ascii_digit() || ch == '-'),
        "Invalid SID"
    );
    let input: Vec<_> = owner.encode_utf16().chain([0]).collect();
    let mut sid = ptr::null_mut();
    let mut name = [0; 512];
    let mut domain = [0; 512];
    let mut kind = 0;
    // SAFETY: The SID allocation is valid until LocalFree. Both output buffers advertise their full capacity.
    unsafe {
        if ConvertStringSidToSidW(input.as_ptr(), &mut sid) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let ok = LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut (name.len() as u32),
            domain.as_mut_ptr(),
            &mut (domain.len() as u32),
            &mut kind,
        );
        let error = io::Error::last_os_error();
        LocalFree(sid);
        if ok == 0 {
            return Err(error.into());
        }
    }
    ensure!(kind == SidTypeUser, "Expected a user account");
    Ok(())
}

fn create_directory(path: &Path) -> Result<()> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: CreateDirectoryW consumes the descriptor synchronously. Only SYSTEM and administrators inherit access.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows_sys::w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let ok = CreateDirectoryW(name.as_ptr(), &security);
        let error = io::Error::last_os_error();
        LocalFree(descriptor);
        if ok == 0 {
            return Err(error.into());
        }
    }
    Ok(())
}

fn wait(service: &Service, state: ServiceState) -> Result<()> {
    let start = Instant::now();
    loop {
        let status = service.query_status()?;
        if status.current_state == state {
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Service transition timed out"
        );
        ensure!(
            status.current_state != ServiceState::Stopped,
            "Service exited during startup"
        );
        thread::sleep(Duration::from_millis(150));
    }
}

fn stop(service: &Service) -> Result<()> {
    let status = service.query_status()?;
    if status.current_state == ServiceState::Stopped {
        return Ok(());
    }
    let pid = status
        .process_id
        .filter(|pid| *pid != 0)
        .context("Missing service process")?;
    // SAFETY: Only a wait handle is requested for the SCM-reported process of the verified service.
    let process = unsafe {
        let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        OwnedHandle::from_raw_handle(raw)
    };
    service.stop()?;
    wait(service, ServiceState::Stopped)?;
    // SAFETY: The owned process handle remains open until the bounded wait returns.
    let exit = unsafe { WaitForSingleObject(process.as_raw_handle(), 10_000) };
    ensure!(exit == WAIT_OBJECT_0, "Service files still in use");
    Ok(())
}

fn start(service: &Service) -> Result<()> {
    service.start::<OsString>(&[])?;
    wait(service, ServiceState::Running)
}

fn info(dir: &Path, owner: &str) -> ServiceInfo {
    ServiceInfo {
        name: NAME.into(),
        display_name: DISPLAY.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: dir.join(HELPER),
        launch_arguments: vec!["--serve".into(), owner.into()],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    }
}

fn remove_files(dir: &Path) -> Result<()> {
    let data = databases()?;
    for file in [HELPER, BINARY]
        .into_iter()
        .chain(data.iter().map(|db| db.name.as_str()))
    {
        let path = dir.join(file);
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    if dir.try_exists()? && fs::read_dir(dir)?.next().is_none() {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

fn replace_files(dir: &Path, files: Vec<(String, NamedTempFile)>, activate: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut previous = Vec::new();
    for (name, _) in &files {
        let path = dir.join(name);
        let backup = if path.try_exists()? {
            Some(stage(&path, dir)?)
        } else {
            None
        };
        previous.push((path, backup));
    }
    let mut changed = 0;
    let result = (|| {
        for ((_, file), (target, _)) in files.into_iter().zip(&previous) {
            file.persist(target)?;
            changed += 1;
        }
        activate()
    })();
    if let Err(error) = result {
        for (path, original) in previous.into_iter().take(changed).rev() {
            if let Some(backup) = original {
                backup
                    .persist(path)
                    .with_context(|| format!("{error:#}. Could not restore service files"))?;
            } else {
                fs::remove_file(path)?;
            }
        }
        return Err(error);
    }
    Ok(())
}

fn deploy(manager: &ServiceManager, dir: &Path, owner: &str, existing: Option<&Service>) -> Result<()> {
    let source = std::env::current_exe()?;
    let core = stage(&source.with_file_name(BINARY), dir)?;
    verify_core(core.path())?;
    let helper = stage(&source, dir)?;
    let mut files = vec![(BINARY.to_owned(), core), (HELPER.to_owned(), helper)];
    for db in databases()? {
        let file = db.stage(&source, dir)?;
        files.push((db.name, file));
    }
    let config = info(dir, owner);
    if let Some(service) = existing {
        let running = service.query_status()?.current_state == ServiceState::Running;
        stop(service)?;
        let result = replace_files(dir, files, || {
            service.change_config(&config)?;
            start(service)
        });
        if result.is_err() && running && service.query_status()?.current_state == ServiceState::Stopped {
            start(service).context("Could not restart the previous service")?;
        }
        return result;
    }
    for (name, file) in files {
        file.persist(dir.join(name))?;
    }
    let rights = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::DELETE;
    let installed = manager.create_service(&config, rights)?;
    if let Err(error) = start(&installed) {
        installed.delete()?;
        return Err(error);
    }
    Ok(())
}

pub(super) fn apply(action: ServiceAction, owner: &str) -> Result<()> {
    validate_user(owner)?;
    let mut access = ServiceManagerAccess::CONNECT;
    if action == ServiceAction::Install {
        access |= ServiceManagerAccess::CREATE_SERVICE;
    }
    let manager = ServiceManager::local_computer(None::<&str>, access)?;
    let rights = match action {
        ServiceAction::Install => ServiceAccess::empty(),
        ServiceAction::Start => ServiceAccess::START,
        ServiceAction::Stop => ServiceAccess::STOP,
        ServiceAction::Repair => ServiceAccess::CHANGE_CONFIG | ServiceAccess::STOP | ServiceAccess::START,
        ServiceAction::Uninstall => ServiceAccess::STOP | ServiceAccess::DELETE,
    };
    let current = scm::open(&manager, rights)?;
    let dir = scm::directory()?;
    if action == ServiceAction::Install {
        ensure!(current.is_none(), "Service already exists");
        create_directory(&dir)?;
        let result = deploy(&manager, &dir, owner, None);
        if result.is_err() && scm::open(&manager, ServiceAccess::empty())?.is_none() {
            remove_files(&dir)?;
        }
        return result;
    }
    let service = current.context("Missing GPUI service")?;
    ensure!(scm::owned(&service, owner)?, "Service is not managed by this user");
    if dir.try_exists()? {
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Invalid service directory"
        );
    } else if action == ServiceAction::Repair {
        create_directory(&dir)?;
    }
    match action {
        ServiceAction::Start => start(&service),
        ServiceAction::Stop => stop(&service),
        ServiceAction::Repair => deploy(&manager, &dir, owner, Some(&service)),
        ServiceAction::Uninstall => {
            stop(&service)?;
            service.delete()?;
            drop(service);
            remove_files(&dir)
        }
        ServiceAction::Install => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::{BINARY, HELPER, replace_files, stage};
    use anyhow::{Result, bail};
    use std::fs;

    #[test]
    fn failed_repair_restores_previous_executables_and_databases() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let core = dir.path().join(BINARY);
        let helper = dir.path().join(HELPER);
        fs::write(&core, b"old core")?;
        fs::write(&helper, b"old helper")?;
        let database = dir.path().join("Country.mmdb");
        let new_database = dir.path().join("geosite.dat");
        fs::write(&database, b"old data")?;
        let files = vec![
            (BINARY.to_owned(), stage(&helper, dir.path())?),
            (HELPER.to_owned(), stage(&core, dir.path())?),
            ("Country.mmdb".to_owned(), stage(&helper, dir.path())?),
            ("geosite.dat".to_owned(), stage(&core, dir.path())?),
        ];
        assert!(
            replace_files(dir.path(), files, || {
                assert_eq!(fs::read(&core)?, b"old helper");
                assert_eq!(fs::read(&helper)?, b"old core");
                assert_eq!(fs::read(&database)?, b"old helper");
                assert!(new_database.try_exists()?);
                bail!("Simulated service startup failure");
            })
            .is_err()
        );
        assert_eq!(fs::read(core)?, b"old core");
        assert_eq!(fs::read(helper)?, b"old helper");
        assert_eq!(fs::read(database)?, b"old data");
        assert!(!new_database.try_exists()?);
        Ok(())
    }
}
