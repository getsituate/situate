use ring::signature::Ed25519KeyPair;
use situate_core::sync_pin::PinScope;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    ComparisonCode, ComparisonDecision, Deadline, PairingAttempt, PairingError, PairingKeys,
    PairingRole,
};

pub(crate) struct DeviceKeys {
    pub signing: Ed25519KeyPair,
    pub hpke: Zeroizing<[u8; 32]>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Poll,
    ConfirmMatch,
    Decline,
}

pub(crate) enum Status {
    WaitingForCode,
    Compare(ComparisonCode),
    AwaitingDecision,
    WaitingForPeer,
    GrantSent,
    Admitted,
    Declined,
}

impl Status {
    fn finished(&self) -> bool {
        matches!(self, Self::GrantSent | Self::Admitted | Self::Declined)
    }
}

struct Command {
    action: Action,
    reply: oneshot::Sender<Result<Status, PairingError>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    pub window: String,
    pub view: View,
    pub binding: PinScope,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum View {
    Chooser(Uuid),
    Workspace { location: String, session: usize },
}

pub(crate) struct AttemptActor {
    owner: Owner,
    outbound: mpsc::Sender<Command>,
    stopped: CancellationToken,
    deadline: Deadline,
    request: situate_sync_protocol::Id,
}

impl AttemptActor {
    pub(crate) fn spawn(
        owner: Owner,
        attempt: PairingAttempt,
        keys: DeviceKeys,
    ) -> Result<Self, PairingError> {
        let live = attempt.live.as_ref().ok_or(PairingError::Closed)?;
        if owner.binding != attempt.selection.target.pin_scope()
            || !matches!(
                (&owner.view, live.role),
                (View::Chooser(_), PairingRole::Recipient)
                    | (View::Workspace { .. }, PairingRole::Approver)
            )
        {
            return Err(PairingError::ScopeMismatch);
        }
        let deadline = live.deadline;
        let request = attempt.view.context.attempt;
        let remaining = deadline.check()?;
        let (outbound, mut commands) = mpsc::channel::<Command>(1);
        let stopped = CancellationToken::new();
        let stop = stopped.clone();
        tokio::spawn(async move {
            let mut session = Session {
                attempt,
                keys,
                phase: Phase::WaitingForCode,
            };
            let timeout = tokio::time::sleep(remaining);
            tokio::pin!(timeout);
            loop {
                let command = tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut timeout => break,
                    command = commands.recv() => command,
                };
                let Some(command) = command else {
                    break;
                };
                if command.reply.is_closed() {
                    continue;
                }
                let result = tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut timeout => break,
                    result = session.handle(command.action) => result,
                };
                let finished =
                    result.as_ref().is_ok_and(Status::finished) || session.attempt.live.is_none();
                // A code whose IPC call disappeared must not arm a confirmation.
                if command.reply.send(result).is_err() || finished {
                    break;
                }
            }
        });
        Ok(Self {
            owner,
            outbound,
            stopped,
            deadline,
            request,
        })
    }

    pub(crate) fn request_id(&self) -> situate_sync_protocol::Id {
        self.request
    }

    pub(crate) async fn call(&self, owner: &Owner, action: Action) -> Result<Status, PairingError> {
        if owner != &self.owner {
            return Err(PairingError::ScopeMismatch);
        }
        let (reply, result) = oneshot::channel();
        self.outbound
            .try_send(Command { action, reply })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => PairingError::Busy,
                mpsc::error::TrySendError::Closed(_) => self.closed(),
            })?;
        result.await.map_err(|_| self.closed())?
    }

    /// Stop the local interaction without claiming that the relay cancelled it.
    pub(crate) fn stop(&self) {
        self.stopped.cancel();
    }

    #[cfg(test)]
    pub(crate) async fn wait_closed(&self) {
        self.outbound.closed().await;
    }

    fn closed(&self) -> PairingError {
        self.deadline.check().err().unwrap_or(PairingError::Closed)
    }
}

impl Drop for AttemptActor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy)]
enum Phase {
    WaitingForCode,
    Comparing,
    Confirmed,
}

struct Session {
    attempt: PairingAttempt,
    keys: DeviceKeys,
    phase: Phase,
}

impl Session {
    async fn handle(&mut self, action: Action) -> Result<Status, PairingError> {
        let result = self.advance(action).await;
        if matches!(
            (action, &result),
            (Action::Poll, Err(PairingError::AccountBusy))
        ) {
            return Ok(match self.phase {
                Phase::WaitingForCode => Status::WaitingForCode,
                Phase::Comparing => Status::AwaitingDecision,
                Phase::Confirmed => Status::WaitingForPeer,
            });
        }
        result
    }

    async fn advance(&mut self, action: Action) -> Result<Status, PairingError> {
        let live = self.attempt.live.as_ref().ok_or(PairingError::Closed)?;
        live.deadline.check()?;
        let role = live.role;
        let keys = PairingKeys {
            scope: self.attempt.selection.target.pin_scope(),
            signing: &self.keys.signing,
            hpke: &self.keys.hpke,
        };
        match (action, self.phase) {
            (Action::Decline, _) => {
                self.attempt.cancel().await?;
                Ok(Status::Declined)
            }
            (Action::Poll, Phase::WaitingForCode) => {
                let Some(code) = self.attempt.poll_comparison().await? else {
                    return Ok(Status::WaitingForCode);
                };
                self.phase = Phase::Comparing;
                Ok(Status::Compare(code))
            }
            (Action::Poll, Phase::Comparing) => Ok(Status::AwaitingDecision),
            (Action::ConfirmMatch, Phase::Comparing) => {
                self.attempt
                    .confirm_comparison(ComparisonDecision::Matches, &keys)
                    .await?;
                self.phase = Phase::Confirmed;
                Ok(Status::WaitingForPeer)
            }
            (Action::Poll, Phase::Confirmed) => match role {
                PairingRole::Approver => {
                    if self.attempt.poll_approve(&keys).await? {
                        Ok(Status::GrantSent)
                    } else {
                        Ok(Status::WaitingForPeer)
                    }
                }
                PairingRole::Recipient => {
                    if self.attempt.poll_admit(&keys).await?.is_some() {
                        Ok(Status::Admitted)
                    } else {
                        Ok(Status::WaitingForPeer)
                    }
                }
            },
            (Action::ConfirmMatch, _) => Err(PairingError::NotCompared),
        }
    }
}
