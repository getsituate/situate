use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Extension,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response, Sse, sse::Event},
    routing::{MethodRouter, get},
};
use futures_util::{Stream, StreamExt, stream};
use situate_backend::events::{Hint, RETRY_DELAY};
use tokio::{
    sync::Semaphore,
    time::{Instant, MissedTickBehavior, interval_at},
};

use super::{AccountState, HttpError, HttpResult, auth_error, blocking, empty_bearer_request};

const HEARTBEAT: Duration = Duration::from_secs(20);

pub(super) fn route<M: Send + 'static>() -> MethodRouter<AccountState<M>> {
    get(events::<M>).layer(Extension(Arc::new(Semaphore::new(2))))
}

fn deferred() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, RETRY_DELAY.as_secs().to_string())],
    )
        .into_response()
}

async fn events<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(handshakes): Extension<Arc<Semaphore>>,
    request: Request,
) -> HttpResult<Response> {
    // Axum also dispatches HEAD to GET. It must not retire an existing listener.
    if request.method() != Method::GET {
        return Err(HttpError(StatusCode::METHOD_NOT_ALLOWED));
    }
    if request.uri().query().is_some() {
        return Err(HttpError(StatusCode::BAD_REQUEST));
    }
    let bearer = empty_bearer_request(request).await?;
    let Ok(slot) = handshakes.try_acquire_owned() else {
        return Ok(deferred());
    };
    let mut drain = state.drain.subscribe();
    let listener = blocking(state, move |account| {
        let _slot = slot;
        account.store.listen(&bearer).map_err(auth_error)
    })
    .await?;
    Ok(match listener {
        Some(listener) => response(
            stream::unfold(listener, |mut listener| async move {
                let hint = listener.next().await?;
                Some((hint, listener))
            })
            .take_until(async move {
                let _ = drain.wait_for(|done| *done).await;
            }),
        ),
        None => deferred(),
    })
}

fn response(hints: impl Stream<Item = Hint> + Send + 'static) -> Response {
    let mut heartbeat = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let events = stream::unfold(
        Some((Box::pin(hints), heartbeat, true)),
        |state| async move {
            let (mut hints, mut heartbeat, ready) = state?;
            let event = if ready {
                Event::default().event("ready").data("1")
            } else {
                tokio::select! {
                    biased;
                    _ = heartbeat.tick() => Event::default().comment("keep-alive"),
                    hint = hints.next() => match hint? {
                        Hint::Changed => Event::default().event("changed").data("1"),
                        Hint::Reconnect => {
                            let delay = RETRY_DELAY.as_secs().to_string();
                            return Some((Ok(Event::default().event("reconnect").data(delay)), None));
                        }
                    },
                }
            };
            Some((Ok::<_, Infallible>(event), Some((hints, heartbeat, false))))
        },
    );
    Sse::new(events).into_response()
}

#[cfg(test)]
mod tests;
