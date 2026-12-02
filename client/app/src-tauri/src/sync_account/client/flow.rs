use std::{sync::Mutex, time::Duration};

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Reason, Secret};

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
    pub fn start(&self) -> Result<CancellationToken, Reason> {
        let mut current = self.0.lock().map_err(|_| Reason::Storage)?;
        let token = CancellationToken::new();
        if let Some(previous) = current.replace(Attempt {
            token: token.clone(),
            challenge: None,
        }) {
            previous.token.cancel();
        }
        Ok(token)
    }

    pub fn cancel(&self) -> Result<(), Reason> {
        if let Some(previous) = self.0.lock().map_err(|_| Reason::Storage)?.take() {
            previous.token.cancel();
        }
        Ok(())
    }

    pub fn cancel_for(&self, email: &str) -> Result<(), Reason> {
        let mut current = self.0.lock().map_err(|_| Reason::Storage)?;
        if current
            .as_ref()
            .and_then(|a| a.challenge.as_ref())
            .is_some_and(|c| c.email == email)
            && let Some(previous) = current.take()
        {
            previous.token.cancel();
        }
        Ok(())
    }

    pub fn update(
        &self,
        token: &CancellationToken,
        challenge: Option<Challenge>,
    ) -> Result<(), Reason> {
        let mut current = self.0.lock().map_err(|_| Reason::Storage)?;
        if token.is_cancelled() {
            return Err(Reason::Cancelled);
        }
        current.as_mut().ok_or(Reason::Cancelled)?.challenge = challenge;
        Ok(())
    }

    pub fn admitted(
        &self,
        email: &str,
        id: &str,
        needs_ticket: bool,
    ) -> Result<(CancellationToken, Instant, Option<Secret>), Reason> {
        let mut current = self.0.lock().map_err(|_| Reason::Storage)?;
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
        Ok((attempt.token.clone(), challenge.deadline, challenge.ticket))
    }
}
