#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    if let Err(error) = clash_verge_app::run_helper() {
        let code = error
            .chain()
            .find_map(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .and_then(std::io::Error::raw_os_error)
            })
            .unwrap_or(1);
        std::process::exit(code);
    }
}
