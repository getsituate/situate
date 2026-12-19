use futures_util::FutureExt;
use tokio::time::advance;

use super::*;

#[tokio::test(start_paused = true)]
async fn idle_stream_keeps_sending_comments_and_rotation_ends_after_the_delay_frame() {
    let (sender, receiver) = tokio::sync::mpsc::channel(2);
    let response = response(stream::unfold(receiver, |mut receiver| async move {
        Some((receiver.recv().await?, receiver))
    }));
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let mut body = response.into_body().into_data_stream();
    let mut next = || body.next().now_or_never().unwrap().unwrap().unwrap();
    assert_eq!(next(), "event: ready\ndata: 1\n\n");
    for _ in 0..2 {
        advance(Duration::from_secs(21)).await;
        assert_eq!(next(), ": keep-alive\n\n");
    }
    sender.try_send(Hint::Changed).unwrap();
    assert_eq!(next(), "event: changed\ndata: 1\n\n");
    sender.try_send(Hint::Reconnect).unwrap();
    drop(sender);
    assert_eq!(next(), "event: reconnect\ndata: 10\n\n");
    advance(Duration::from_secs(30)).await;
    assert!(matches!(body.next().now_or_never(), Some(None)));
}
