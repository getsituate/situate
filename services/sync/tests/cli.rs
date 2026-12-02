use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use tempfile::tempdir;

const TIMEOUT: Duration = Duration::from_secs(8);

struct Service(Child);

impl Service {
    fn start(listen: &str, data: &Path, ready: &Path, initialize: bool) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-sync"));
        command
            .args(["--listen", listen, "--data-dir"])
            .arg(data)
            .arg("--ready-file")
            .arg(ready);
        if initialize {
            command.arg("--initialize");
        }
        Self(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn wait_ready(&mut self, path: &Path) -> SocketAddrV4 {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match fs::read_to_string(path) {
                Ok(line) => {
                    let address = line
                        .strip_prefix("http://")
                        .unwrap()
                        .strip_suffix('\n')
                        .unwrap();
                    let bound: SocketAddrV4 = address.parse().unwrap();
                    assert_eq!(*bound.ip(), Ipv4Addr::LOCALHOST);
                    assert_ne!(bound.port(), 0);
                    return bound;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot read readiness file: {error}"),
            }
            assert!(Instant::now() < deadline, "service did not become ready");
            if let Some(status) = self.0.try_wait().unwrap() {
                panic!(
                    "service exited before readiness: {status}: {}",
                    self.stderr()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "service did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stderr(&mut self) -> String {
        let mut stderr = String::new();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        stderr
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(address: SocketAddrV4, request: &[u8]) -> String {
    let mut stream = TcpStream::connect_timeout(&address.into(), TIMEOUT).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.write_all(request).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.lines().next().unwrap().into()
}

#[test]
fn initializes_binds_and_restarts_without_replacing_readiness() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data dir");
    let ready = dir.path().join("first.ready");
    let mut service = Service::start("127.0.0.1:0", &data, &ready, true);
    let address = service.wait_ready(&ready);
    assert_eq!(
        request(address, b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        request(address, b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        request(address, b"GET /sync HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 404 Not Found"
    );
    assert_eq!(
        request(
            address,
            b"POST /bootstrap HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 405 Method Not Allowed"
    );
    assert_eq!(
        request(address, &[b'A'; 4096]),
        "HTTP/1.1 431 Request Header Fields Too Large"
    );
    drop(service);

    let original = fs::read(&ready).unwrap();
    let mut service = Service::start("127.0.0.1:0", &data, &ready, false);
    assert!(!service.wait_exit().success());
    assert!(service.stderr().contains("cannot publish readiness"));
    assert_eq!(fs::read(&ready).unwrap(), original);

    let new_ready = dir.path().join("second.ready");
    let mut service = Service::start("127.0.0.1:0", &data, &new_ready, false);
    let new_address = service.wait_ready(&new_ready);
    assert_eq!(
        request(
            new_address,
            b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(fs::read(&ready).unwrap(), original);
}

#[test]
fn failed_bind_or_open_never_reports_readiness() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let ready = dir.path().join("ready");
    let mut missing = Service::start("127.0.0.1:0", &data, &ready, false);
    assert!(!missing.wait_exit().success());
    assert!(missing.stderr().contains("cannot open store"));
    assert!(!ready.exists());
    assert!(!data.exists());

    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bad_bind = Service::start(
        &occupied.local_addr().unwrap().to_string(),
        &data,
        &ready,
        true,
    );
    assert!(!bad_bind.wait_exit().success());
    assert!(bad_bind.stderr().contains("cannot bind listener"));
    assert!(!ready.exists());
    assert!(!data.exists());

    fs::create_dir(&data).unwrap();
    fs::write(data.join("sync.sqlite3"), b"not a database").unwrap();
    let mut corrupt = Service::start("127.0.0.1:0", &data, &ready, true);
    assert!(!corrupt.wait_exit().success());
    assert!(corrupt.stderr().contains("cannot open store"));
    assert!(!ready.exists());
    assert_eq!(
        fs::read(data.join("sync.sqlite3")).unwrap(),
        b"not a database"
    );
}
