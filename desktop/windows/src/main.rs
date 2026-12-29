#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod native;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match std::panic::catch_unwind(shell::run) {
        Ok(Ok(())) => std::process::ExitCode::SUCCESS,
        result => {
            match result {
                Ok(Err(error)) => native::alert(&format!("{error:#}")),
                _ => native::alert("图形界面启动失败或意外退出。请检查显卡驱动和 Direct3D 支持。"),
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Clash Verge GPUI requires Windows.");
}
