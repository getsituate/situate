use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use situate_sync::Store;

use crate::retention;

const MAX_HEADER_BYTES: usize = 4096;
const MAX_HEADERS: usize = 32;
const WORKERS: usize = 4;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn serve(listener: TcpListener, store: Store) -> io::Result<()> {
    let store = Arc::new(Mutex::new(store));
    for _ in 1..WORKERS {
        let worker = listener.try_clone()?;
        let store = store.clone();
        thread::Builder::new().spawn(move || accept(worker, &store))?;
    }
    let maintenance = store.clone();
    thread::Builder::new().spawn(move || {
        loop {
            thread::sleep(retention::SWEEP_INTERVAL);
            match maintenance.lock() {
                Ok(mut store) => retention::sweep(&mut store),
                Err(_) => break,
            }
        }
    })?;
    accept(listener, &store)
}

fn accept(listener: TcpListener, store: &Mutex<Store>) -> io::Result<()> {
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = respond(stream, store);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn respond(mut stream: TcpStream, store: &Mutex<Store>) -> io::Result<()> {
    let status = read_request(&mut stream, store)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let extra_headers = if status == "405 Method Not Allowed" {
        "Allow: GET\r\n"
    } else {
        ""
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n{extra_headers}\r\n"
    )
}

fn read_request(stream: &mut TcpStream, store: &Mutex<Store>) -> io::Result<&'static str> {
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut buffer = [0; MAX_HEADER_BYTES];
    let mut used = 0;
    while used < buffer.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(remaining))?;
        let n = stream.read(&mut buffer[used..])?;
        if n == 0 {
            return Ok("400 Bad Request");
        }
        let end = used + n;
        if buffer[used.saturating_sub(3)..end]
            .windows(4)
            .any(|window| window == b"\r\n\r\n")
        {
            let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
            let mut request = httparse::Request::new(&mut headers);
            return Ok(match request.parse(&buffer[..end]) {
                Ok(httparse::Status::Complete(_)) => match (request.method, request.path) {
                    (Some("GET"), Some("/healthz")) => "200 OK",
                    (Some("GET"), Some("/readyz")) => {
                        if store
                            .try_lock()
                            .is_ok_and(|mut store| store.check_connection().is_ok())
                        {
                            "200 OK"
                        } else {
                            "503 Service Unavailable"
                        }
                    }
                    (Some("GET"), _) => "404 Not Found",
                    _ => "405 Method Not Allowed",
                },
                Err(httparse::Error::TooManyHeaders) => "431 Request Header Fields Too Large",
                _ => "400 Bad Request",
            });
        }
        used = end;
    }
    Ok("431 Request Header Fields Too Large")
}
