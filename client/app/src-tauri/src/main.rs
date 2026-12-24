#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(code) = situate_core::sync_pack::run_pack_preflight_worker() {
        return code;
    }
    situate_client::run();
    std::process::ExitCode::SUCCESS
}
