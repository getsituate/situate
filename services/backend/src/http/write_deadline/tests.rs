use std::task::Waker;

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

use super::*;

const STALL: Duration = Duration::from_secs(10);

#[tokio::test(start_paused = true)]
async fn a_flush_without_write_progress_does_not_extend_the_write_deadline() {
    let (writer, _reader) = duplex(1);
    let mut writer = DeadlineStream::new(writer, STALL);
    writer.write_all(b"a").await.unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut writer).poll_write(&mut cx, b"b").is_pending());
    tokio::time::advance(Duration::from_secs(9)).await;
    writer.flush().await.unwrap();
    assert!(Pin::new(&mut writer).poll_write(&mut cx, b"b").is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    let Poll::Ready(Err(error)) = Pin::new(&mut writer).poll_write(&mut cx, b"b") else {
        panic!("expected a timed-out write")
    };
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[tokio::test(start_paused = true)]
async fn actual_write_progress_starts_a_new_stall_deadline() {
    let (writer, mut reader) = duplex(1);
    let mut writer = DeadlineStream::new(writer, STALL);
    writer.write_all(b"a").await.unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut writer).poll_write(&mut cx, b"b").is_pending());
    tokio::time::advance(Duration::from_secs(9)).await;
    assert_eq!(reader.read_u8().await.unwrap(), b'a');
    assert!(matches!(
        Pin::new(&mut writer).poll_write(&mut cx, b"bc"),
        Poll::Ready(Ok(1))
    ));
    assert!(Pin::new(&mut writer).poll_write(&mut cx, b"c").is_pending());
    tokio::time::advance(Duration::from_secs(9)).await;
    assert!(Pin::new(&mut writer).poll_write(&mut cx, b"c").is_pending());
    assert_eq!(reader.read_u8().await.unwrap(), b'b');
    writer.write_all(b"c").await.unwrap();
    assert_eq!(reader.read_u8().await.unwrap(), b'c');
}
