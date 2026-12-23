use std::{io, path::Path, process::ExitCode};

use situate_sync_protocol::AuthenticatedPack;

use super::{PackPreflight, PackPreflightLimits};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(windows, all(test, target_os = "macos")))]
mod stream;

#[cfg(windows)]
use situate_host::{PackWorker, PackWorkerHost};

#[cfg(windows)]
pub(super) fn decode(
    mut pack: impl io::Read + io::Seek + Send,
    limits: PackPreflightLimits,
    deadline: std::time::Instant,
    sink: &mut impl super::preflight::PackSink,
) -> io::Result<PackPreflight> {
    let mut header = [0; 12];
    pack.read_exact(&mut header)
        .map_err(|_| super::invalid_pack("Truncated Git pack"))?;
    if &header[..8] != super::PACK_V2 {
        return Err(super::invalid_pack("Unsupported Git pack header"));
    }
    let count = u32::from_be_bytes(header[8..].try_into().unwrap());
    if count > limits.objects {
        return Err(super::pack_object_limit());
    }
    pack.rewind()?;
    PackWorker::run(
        deadline,
        move |input| stream::send(pack, limits, input),
        |output| stream::receive(io::BufReader::new(output), limits, count, sink),
    )
}

#[cfg(all(test, windows))]
#[test]
fn situate_pack_worker_v1() {
    let code = run_pack_preflight_worker();
    if PackWorker::is_isolated() {
        std::process::exit(i32::from(code != Some(ExitCode::SUCCESS)));
    }
    assert_ne!(code, Some(ExitCode::SUCCESS));
}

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
    #[cfg(windows)]
    {
        if installed_executable != std::env::current_exe()?.canonicalize()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let length = pack.byte_length();
        let (pack, limits) =
            super::bind_ordinary_pack(pack, length, super::clamp_network_limits(limits))?;
        decode(
            pack,
            limits,
            std::time::Instant::now() + std::time::Duration::from_secs(15),
            &mut (),
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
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
        let mode = std::env::args_os().nth(1)?;
        #[cfg(windows)]
        if mode == PackWorker::MODE {
            return Some(
                if PackWorker::is_isolated()
                    && stream::scan(io::stdin().lock(), io::BufWriter::new(io::stderr().lock()))
                        .is_ok()
                {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                },
            );
        }
        (mode == MODE).then_some(ExitCode::FAILURE)
    }
}
