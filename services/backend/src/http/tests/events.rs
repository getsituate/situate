use axum::body::BodyDataStream;
use futures_util::{FutureExt, StreamExt};

use super::*;

const EVENTS: &str = "/v1/sync/events";

async fn open(app: &Router, token: &str) -> Response {
    app.clone()
        .oneshot(
            Request::get(EVENTS)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

pub(super) fn frame(stream: &mut BodyDataStream, expected: &[u8]) {
    let bytes = stream
        .next()
        .now_or_never()
        .expect("frame pending")
        .expect("stream closed")
        .unwrap();
    assert_eq!(&bytes[..], expected);
}

pub(super) fn closed(stream: &mut BodyDataStream) {
    assert!(matches!(stream.next().now_or_never(), Some(None)));
}

pub(super) async fn listen(app: &Router, token: &str) -> BodyDataStream {
    let response = open(app, token).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let mut stream = response.into_body().into_data_stream();
    frame(&mut stream, b"event: ready\ndata: 1\n\n");
    stream
}

#[test]
fn events_require_a_current_bearer_and_close_on_sign_out() {
    fixture(async |state| {
        let app = local_router(state.clone());
        for request in [
            Request::get(EVENTS),
            Request::get(EVENTS)
                .header(header::AUTHORIZATION, "Bearer one")
                .header(header::AUTHORIZATION, "Bearer two"),
        ] {
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
            empty(response, StatusCode::UNAUTHORIZED).await;
        }
        let token = sign_in(&app, &state, EMAIL, 1).await;
        let mut stream = listen(&app, &token).await;
        let authorization = format!("Bearer {token}");
        for (request, status) in [
            (Request::head(EVENTS), StatusCode::METHOD_NOT_ALLOWED),
            (
                Request::get("/v1/sync/events?token=other"),
                StatusCode::BAD_REQUEST,
            ),
            (
                Request::get(EVENTS).header(header::CONTENT_LENGTH, "1"),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    request
                        .header(header::AUTHORIZATION, &authorization)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
        }
        assert!(stream.next().now_or_never().is_none());
        empty(
            sign_out_at(&app, "/v1/account/sign-out", Some(&authorization)).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        closed(&mut stream);
        empty(open(&app, &token).await, StatusCode::UNAUTHORIZED).await;
    });
}

#[test]
fn rapid_duplicates_get_a_retry_delay_without_interrupting_the_last_stream_or_readiness() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let token = sign_in(&app, &state, EMAIL, 1).await;
        let mut stream = listen(&app, &token).await;
        for _ in 0..4 {
            let next = listen(&app, &token).await;
            frame(&mut stream, b"event: reconnect\ndata: 10\n\n");
            closed(&mut stream);
            stream = next;
        }
        let deferred = open(&app, &token).await;
        assert_eq!(deferred.headers()[header::RETRY_AFTER], "10");
        empty(deferred, StatusCode::TOO_MANY_REQUESTS).await;
        assert!(stream.next().now_or_never().is_none());
        let ready = app
            .clone()
            .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        empty(ready, StatusCode::OK).await;
        drop(stream);
        let mut fresh = listen(&app, &token).await;
        empty(
            sign_out(&app, Some(&format!("Bearer {token}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        closed(&mut fresh);
    });
}
