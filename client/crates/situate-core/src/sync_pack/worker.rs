use std::{io, path::Path, process::ExitCode};

use situate_sync_protocol::AuthenticatedPack;

use super::{PackPreflight, PackPreflightLimits};

#[cfg(target_os = "macos")]
mod macos;

const MODE: &str = "--situate-pack-preflight-v1";

/// Checks authenticated pack framing and inflation in a separate process, without
/// indexing or opening a repository. The native entry point must dispatch
/// [`run_pack_preflight_worker`] before starting app services. Supply the absolute,
/// canonical installed executable path from trusted installation configuration,
/// not from a workspace, request, or environment variable. The installation
/// must not replace the executable during the lifetime of the supervising process.
pub fn preflight_authenticated_pack_isolated(
    pack: AuthenticatedPack,
    limits: PackPreflightLimits,
    installed_executable: &Path,
) -> io::Result<PackPreflight> {
    #[cfg(target_os = "macos")]
    {
        macos::preflight(pack, limits, installed_executable)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pack, limits, installed_executable);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Isolated Git pack preflight is unavailable on this platform",
        ))
    }
}

/// Handles the private worker invocation. If it returns an exit code, the
/// executable must exit with it without starting the application.
#[must_use]
pub fn run_pack_preflight_worker() -> Option<ExitCode> {
    #[cfg(target_os = "macos")]
    {
        macos::dispatch()
    }
    #[cfg(not(target_os = "macos"))]
    {
        (std::env::args_os().nth(1).as_deref() == Some(MODE.as_ref())).then_some(ExitCode::FAILURE)
    }
}
