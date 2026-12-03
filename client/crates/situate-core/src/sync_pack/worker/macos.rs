use std::{
    env, fs,
    io::{self, Read, Seek, SeekFrom, Write},
    net::Shutdown,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::Path,
    process::ExitCode,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use situate_sync_protocol::AuthenticatedPack;

use super::{MODE, PackPreflight, PackPreflightLimits};
use crate::sync_pack::{invalid_pack, pack_size_limit, preflight_ordinary_pack};

mod process;

const MAXIMUM: PackPreflightLimits = PackPreflightLimits {
    pack_bytes: 64 * 1024 * 1024,
    objects: 100_000,
    object_bytes: 64 * 1024 * 1024,
    inflated_bytes: 256 * 1024 * 1024,
};
const WALL_SECONDS: u32 = 15;
const POLL: Duration = Duration::from_millis(2);
const ACCEPTED: u8 = 0;
const REJECTED: u8 = 1;
const LIMIT: u8 = 2;
const UNAVAILABLE: u8 = 3;
static ACTIVE: Mutex<()> = Mutex::new(());

pub(super) fn preflight(
    mut pack: AuthenticatedPack,
    limits: PackPreflightLimits,
    installed: &Path,
) -> io::Result<PackPreflight> {
    let _slot = ACTIVE
        .try_lock()
        .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "Pack worker slot is busy"))?;
    check_installation(installed)?;
    let length = pack.byte_length();
    if length > limits.pack_bytes.min(MAXIMUM.pack_bytes) {
        return Err(pack_size_limit());
    }
    if pack.seek(SeekFrom::End(0))? != length {
        return Err(invalid_pack("Git pack length does not match the manifest"));
    }
    pack.rewind()?;
    supervise(
        installed,
        PackPreflightLimits {
            pack_bytes: length,
            objects: limits.objects.min(MAXIMUM.objects),
            object_bytes: limits.object_bytes.min(MAXIMUM.object_bytes),
            inflated_bytes: limits.inflated_bytes.min(MAXIMUM.inflated_bytes),
        },
        pack,
    )
}

fn check_installation(installed: &Path) -> io::Result<()> {
    let rejected = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Pack worker path is not the installed running executable",
        )
    };
    let running = env::current_exe()?.canonicalize()?;
    if !installed.is_absolute()
        || installed.as_os_str() != installed.canonicalize()?.as_os_str()
        || installed != running
    {
        return Err(rejected());
    }
    // Same-user code and trusted installers can replace the app; the installation
    // must not be writable by other users while selecting and launching the child.
    let uid = unsafe { libc::geteuid() };
    for (index, path) in installed.ancestors().enumerate() {
        let metadata = fs::symlink_metadata(path)?;
        let kind_ok = if index == 0 {
            metadata.is_file() && metadata.mode() & 0o6000 == 0
        } else {
            metadata.is_dir()
        };
        if !kind_ok
            || metadata.mode() & 0o022 != 0
            || !matches!(metadata.uid(), 0) && metadata.uid() != uid
        {
            return Err(rejected());
        }
    }
    Ok(())
}

fn supervise(
    installed: &Path,
    limits: PackPreflightLimits,
    pack: impl Read,
) -> io::Result<PackPreflight> {
    let deadline = Instant::now() + Duration::from_secs(u64::from(WALL_SECONDS));
    let (channel, child_end) = UnixStream::pair()?;
    channel.set_nonblocking(true)?;
    process::suppress_sigpipe(&channel)?;
    let child = process::Child::spawn(installed, &child_end)?;
    drop(child_end);
    exchange(channel, child, limits, pack, deadline)
}

fn exchange(
    mut channel: UnixStream,
    mut child: process::Child,
    limits: PackPreflightLimits,
    pack: impl Read,
    deadline: Instant,
) -> io::Result<PackPreflight> {
    let header = [
        limits.pack_bytes.to_be_bytes(),
        u64::from(limits.objects).to_be_bytes(),
        limits.object_bytes.to_be_bytes(),
        limits.inflated_bytes.to_be_bytes(),
    ];
    let mut input = header.as_flattened().chain(pack);
    let mut buffer = [0; 8 * 1024];
    let mut pending = 0..0;
    let mut channel_closed = false;
    let mut sent_eof = false;
    let status = loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Pack worker timed out",
            ));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if channel_closed {
            thread::sleep(POLL);
            continue;
        }
        if pending.is_empty() {
            let count = match input.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                match channel.shutdown(Shutdown::Write) {
                    Ok(()) => sent_eof = true,
                    Err(error) if peer_closed(&error) => (),
                    Err(error) => return Err(error),
                }
                channel_closed = true;
                continue;
            }
            pending = 0..count;
        }
        match channel.write(&buffer[pending.clone()]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => pending.start += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(error) if peer_closed(&error) => channel_closed = true,
            Err(error) => return Err(error),
        }
    };
    if !libc::WIFEXITED(status) {
        return Err(io::Error::other("Pack worker terminated"));
    }
    match libc::WEXITSTATUS(status) as u8 {
        ACCEPTED if sent_eof => {
            let mut response = [0; 12];
            channel.read_exact(&mut response)?;
            if channel.read(&mut [0])? != 0 {
                return Err(invalid_pack("Unexpected pack worker response"));
            }
            let objects = u32::from_be_bytes(response[..4].try_into().unwrap());
            let inflated_bytes = u64::from_be_bytes(response[4..].try_into().unwrap());
            if objects > limits.objects || inflated_bytes > limits.inflated_bytes {
                return Err(invalid_pack("Invalid pack worker totals"));
            }
            Ok(PackPreflight {
                objects,
                inflated_bytes,
            })
        }
        REJECTED => Err(invalid_pack("Pack worker rejected the pack")),
        LIMIT => Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Pack worker budget exceeded",
        )),
        UNAVAILABLE => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Pack worker isolation is unavailable",
        )),
        _ => Err(io::Error::other("Invalid pack worker exit")),
    }
}

fn peer_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::NotConnected
    )
}

pub(super) fn dispatch() -> Option<ExitCode> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(MODE.as_ref()) {
        return None;
    }
    if args.next().is_some() || process::restrict().is_err() {
        return Some(ExitCode::from(UNAVAILABLE));
    }
    let result = scan(io::stdin().lock(), io::stdout().lock());
    Some(ExitCode::from(match result {
        Ok(()) => ACCEPTED,
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => LIMIT,
        Err(_) => REJECTED,
    }))
}

fn scan(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut read_limit = || {
        let mut bytes = [0; 8];
        input.read_exact(&mut bytes)?;
        Ok::<_, io::Error>(u64::from_be_bytes(bytes))
    };
    let limits = PackPreflightLimits {
        pack_bytes: read_limit()?,
        objects: u32::try_from(read_limit()?).map_err(invalid_pack)?,
        object_bytes: read_limit()?,
        inflated_bytes: read_limit()?,
    };
    if limits.pack_bytes > MAXIMUM.pack_bytes
        || limits.objects > MAXIMUM.objects
        || limits.object_bytes > MAXIMUM.object_bytes
        || limits.inflated_bytes > MAXIMUM.inflated_bytes
    {
        return Err(pack_size_limit());
    }
    let mut input = input.take(limits.pack_bytes + 1);
    let summary = preflight_ordinary_pack(&mut input, limits)?;
    if input.limit() != 1 {
        return Err(invalid_pack("Unexpected pack worker input length"));
    }
    output.write_all(&summary.objects.to_be_bytes())?;
    output.write_all(&summary.inflated_bytes.to_be_bytes())?;
    output.flush()
}
