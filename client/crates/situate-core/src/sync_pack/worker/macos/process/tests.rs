use std::{env, fs, net::TcpListener, process::Command};

use super::*;

#[test]
fn sandbox_denies_file_network_and_process_access() {
    const PROBE: &str = "SITUATE_PACK_SANDBOX_TEST_FILE";
    if let Some(file) = env::var_os(PROBE) {
        let file = Path::new(&file);
        assert_eq!(fs::read(file).unwrap(), b"local fixture");
        restrict().unwrap();
        assert!(fs::read(file).is_err());
        assert!(fs::File::create(file.with_extension("output")).is_err());
        assert!(TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).is_err());
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            unsafe { libc::_exit(0) };
        }
        if pid > 0 {
            unsafe { libc::waitpid(pid, ptr::null_mut(), 0) };
        }
        assert_eq!(pid, -1);
        for (resource, maximum) in [
            (libc::RLIMIT_CPU, 8),
            (libc::RLIMIT_FSIZE, 0),
            (libc::RLIMIT_CORE, 0),
        ] {
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            assert_eq!(unsafe { libc::getrlimit(resource, &mut limit) }, 0);
            assert!(limit.rlim_cur <= limit.rlim_max && limit.rlim_max <= maximum);
        }
        return;
    }
    let private = tempfile::tempdir().unwrap();
    let fixture = private.path().join("fixture");
    fs::write(&fixture, b"local fixture").unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            concat!(
                module_path!(),
                "::sandbox_denies_file_network_and_process_access"
            )
            .trim_start_matches("situate_core::"),
        ])
        .env_clear()
        .env(PROBE, fixture)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn deadline_kills_and_reaps_a_stalled_worker() {
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe {
            libc::raise(libc::SIGSTOP);
            libc::_exit(0);
        }
    }
    assert!(pid > 0);
    let child = Child(Some(pid));
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) },
        pid
    );
    assert!(libc::WIFSTOPPED(status));
    let (channel, _peer) = UnixStream::pair().unwrap();
    let error = super::super::exchange(
        channel,
        child,
        super::super::MAXIMUM,
        io::empty(),
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(
        unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}
