use std::time::Duration;

use tokio::{sync::Mutex, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{Failure, Reason, Secret};

// The server enforces both deadlines independently; starting the local clock before each
// request ensures a delayed reply cannot extend the permitted local lifetime.
pub(super) const LIFETIME: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(super) struct SignIn(Mutex<Option<Attempt>>);

struct Attempt {
    token: CancellationToken,
    challenge: Option<Challenge>,
}

pub(super) struct Challenge {
    pub email: String,
    pub id: String,
    pub deadline: Instant,
    pub ticket: Option<Secret>,
}

impl SignIn {
    pub async fn start(&self) -> CancellationToken {
        let mut current = self.0.lock().await;
        let token = CancellationToken::new();
        if let Some(previous) = current.replace(Attempt {
            token: token.clone(),
            challenge: None,
        }) {
            previous.token.cancel();
        }
        token
    }

    pub async fn cancel(&self) {
        if let Some(previous) = self.0.lock().await.take() {
            previous.token.cancel();
        }
    }

    pub async fn cancel_for(&self, email: &str) {
        let mut current = self.0.lock().await;
        if current
            .as_ref()
            .and_then(|a| a.challenge.as_ref())
            .is_some_and(|c| c.email == email)
            && let Some(previous) = current.take()
        {
            previous.token.cancel();
        }
    }

    pub async fn complete<T>(
        &self,
        token: &CancellationToken,
        complete: impl FnOnce(&mut Option<Challenge>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut current = self.0.lock().await;
        if token.is_cancelled() {
            return Err(Reason::Cancelled.into());
        }
        // A cancellation or a replacement must order before or after credential persistence.
        complete(&mut current.as_mut().ok_or(Reason::Cancelled)?.challenge)
    }

    pub async fn admit<T>(
        &self,
        email: &str,
        id: &str,
        needs_ticket: bool,
        prepare: impl FnOnce(Option<Secret>) -> Result<T, Reason>,
    ) -> Result<(CancellationToken, Instant, T), Reason> {
        let mut current = self.0.lock().await;
        let attempt = current.as_mut().ok_or(Reason::Rejected)?;
        let challenge = attempt
            .challenge
            .as_ref()
            .filter(|challenge| {
                challenge.email == email
                    && challenge.id == id
                    && challenge.ticket.is_some() == needs_ticket
            })
            .ok_or(Reason::Rejected)?;
        if Instant::now() >= challenge.deadline {
            attempt.challenge = None;
            return Err(Reason::Expired);
        }
        let deadline = challenge.deadline;
        let ticket = challenge.ticket;
        if needs_ticket {
            // A second confirmation cannot recover the outcome of an earlier one.
            attempt.challenge = None;
        }
        Ok((attempt.token.clone(), deadline, prepare(ticket)?))
    }
}
