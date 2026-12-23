use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};

#[test]
fn situate_pack_worker_v1() {
    if !Host::is_isolated() {
        assert!(Host::run(Instant::now(), |_| Ok(()), |_| Ok(())).is_err());
        return;
    }
    assert_eq!(
        std::env::args_os().nth(1).as_deref(),
        Some(Host::MODE.as_ref())
    );
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    if input == "stall" {
        thread::sleep(Duration::from_secs(30));
    }
    let (port, path) = input.split_once('\n').unwrap();
    let address = ([127, 0, 0, 1], port.parse::<u16>().unwrap()).into();
    assert!(TcpStream::connect_timeout(&address, Duration::from_secs(2)).is_err());
    assert_eq!(
        File::open(path).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(std::env::var_os("USERNAME").is_none());
    io::stderr().write_all(b"isolated").unwrap();
    std::process::exit(0);
}

#[test]
fn private_file_is_inaccessible_and_stalled_workers_are_terminated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    std::fs::write(&path, "test").unwrap();
    let exchange = |message: &str, timeout: Duration| {
        Host::run(
            Instant::now() + timeout,
            |mut input| input.write_all(message.as_bytes()),
            |output| {
                let mut bytes = Vec::new();
                output.take(512).read_to_end(&mut bytes)?;
                Ok(bytes)
            },
        )
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let request = format!(
        "{}\n{}",
        listener.local_addr().unwrap().port(),
        path.to_str().unwrap()
    );
    assert_eq!(
        exchange(&request, Duration::from_secs(10)).unwrap(),
        b"isolated"
    );
    assert_eq!(
        exchange("stall", Duration::from_secs(1))
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
}
