use std::{
    fmt,
    fs::File,
    io,
    ops::ControlFlow,
    path::Path,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use situate_core::sync_mutation_journal::{
    MutationJournal, MutationKey, PendingMutation, ReservationJournalState,
};
use situate_sync_protocol::{
    AccountScope, Id, ReservationReceipt, ReservationRequest, ReservationResponse, SessionIdentity,
};
use uuid::Uuid;

use super::{
    Reason, Service,
    client::{Client, VAULT, Vault},
    records::{NewReservationError, RecordError, Records},
};

#[derive(Clone, Copy)]
pub(crate) struct ReservationOwner {
    pub service: Id,
    pub identity: SessionIdentity,
}

impl ReservationOwner {
    fn scope(self) -> AccountScope {
        AccountScope {
            service: self.service,
            account: self.identity.account,
        }
    }

    fn mutation(self, binding: Uuid, operation: Id) -> io::Result<PendingMutation> {
        PendingMutation::new(
            binding,
            self.key(operation),
            self.request(operation).encode(),
        )
    }

    pub(super) fn key(self, operation: Id) -> MutationKey {
        MutationKey {
            action: 32,
            operation,
            service: self.service,
            account: Uuid::from_bytes(*self.identity.account.as_bytes()),
            copy: None,
            device: Uuid::from_bytes(*self.identity.device.as_bytes()),
        }
    }

    pub(super) fn request(self, operation: Id) -> ReservationRequest {
        ReservationRequest::Reserve {
            scope: self.scope(),
            operation,
        }
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(not(any(test, target_vendor = "apple", windows)), allow(dead_code))]
pub(crate) enum ReservationAttempt {
    Start(Id),
    Lookup,
    Resend,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReservationState {
    Idle,
    Pending(Id),
    /// A historical terminal receipt for this binding, not evidence of current access.
    Resolved {
        operation: Id,
        receipt: ReservationReceipt,
    },
}

#[derive(Debug)]
pub(crate) enum ReservationError {
    Unavailable,
    ScopeMismatch,
    Conflict,
    InvalidRecord,
    Storage(io::Error),
    Worker,
    Transport(RecordError),
}

impl fmt::Display for ReservationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => write!(f, "reservation storage: {error}"),
            Self::Transport(error) => write!(f, "reservation request: {error:?}"),
            _ => write!(f, "{self:?}"),
        }
    }
}

impl std::error::Error for ReservationError {}

impl From<io::Error> for ReservationError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::AlreadyExists {
            Self::Conflict
        } else {
            Self::Storage(error)
        }
    }
}

type Preparation = ControlFlow<Result<ReservationState, ReservationError>>;

trait ReservationTransport {
    fn binding_lease(&self) -> Option<Arc<File>> {
        None
    }

    /// Run preparation only after identifying the selected owner, and send only on `Continue`.
    async fn start(
        &self,
        owner: ReservationOwner,
        operation: Id,
        prepare: impl FnOnce() -> Preparation + Send + 'static,
    ) -> Result<ControlFlow<ReservationState, ReservationReceipt>, ReservationError>;

    /// Both the request and its response must use the authenticated session for `owner`.
    async fn exchange(
        &self,
        owner: ReservationOwner,
        bytes: &[u8],
    ) -> Result<ReservationReceipt, ReservationError>;
}

impl Service {
    /// `data` is device-local application storage, and `binding` is the independently selected local binding.
    #[cfg_attr(not(any(target_vendor = "apple", windows)), expect(dead_code))]
    pub(crate) async fn reserve_copy(
        &self,
        data: &Path,
        email: &str,
        binding: Uuid,
        owner: ReservationOwner,
        attempt: ReservationAttempt,
        lease: Arc<File>,
    ) -> Result<ReservationState, ReservationError> {
        let client = self
            .client
            .as_deref()
            .ok_or(ReservationError::Unavailable)?;
        if client.http.service_namespace() != owner.service {
            return Err(ReservationError::ScopeMismatch);
        }
        coordinate(
            data,
            binding,
            owner,
            attempt,
            &NativeTransport {
                client,
                data,
                email,
                lease,
            },
        )
        .await
    }
}

struct NativeTransport<'a> {
    client: &'a Client,
    data: &'a Path,
    email: &'a str,
    lease: Arc<File>,
}

impl NativeTransport<'_> {
    fn records(&self, vault: Arc<dyn Vault>) -> Result<Records<'_>, ReservationError> {
        self.client
            .records(self.data, vault, self.email)
            .map_err(|_| ReservationError::Unavailable)
    }

    async fn verify_owner(
        &self,
        owner: ReservationOwner,
        records: &Records<'_>,
    ) -> Result<(), ReservationError> {
        if owner.service != self.client.http.service_namespace()
            || records
                .identify()
                .await
                .map_err(ReservationError::Transport)?
                != owner.identity
        {
            return Err(ReservationError::ScopeMismatch);
        }
        Ok(())
    }
}

impl ReservationTransport for NativeTransport<'_> {
    fn binding_lease(&self) -> Option<Arc<File>> {
        Some(self.lease.clone())
    }

    async fn start(
        &self,
        owner: ReservationOwner,
        operation: Id,
        prepare: impl FnOnce() -> Preparation + Send + 'static,
    ) -> Result<ControlFlow<ReservationState, ReservationReceipt>, ReservationError> {
        match self
            .records(Arc::new(VAULT))?
            .reserve_new(owner.scope(), owner.identity.device, operation, prepare)
            .await
            .map_err(|error| match error {
                NewReservationError::Transport(error) => ReservationError::Transport(error),
                NewReservationError::OwnerMismatch => ReservationError::ScopeMismatch,
                NewReservationError::PrepareWorker => ReservationError::Worker,
            })? {
            ControlFlow::Continue(receipt) => Ok(ControlFlow::Continue(receipt)),
            ControlFlow::Break(outcome) => outcome.map(ControlFlow::Break),
        }
    }

    async fn exchange(
        &self,
        owner: ReservationOwner,
        bytes: &[u8],
    ) -> Result<ReservationReceipt, ReservationError> {
        let request =
            ReservationRequest::decode(bytes).map_err(|_| ReservationError::InvalidRecord)?;
        let (ReservationRequest::Reserve { scope, .. }
        | ReservationRequest::ReadReceipt { scope, .. }) = request
        else {
            return Err(ReservationError::InvalidRecord);
        };
        if scope != owner.scope() || request.service() != self.client.http.service_namespace() {
            return Err(ReservationError::ScopeMismatch);
        }
        let vault = SameBearer {
            vault: VAULT,
            admitted: Mutex::new(None),
        };
        let records = self.records(Arc::new(vault))?;
        self.verify_owner(owner, &records).await?;
        match request {
            ReservationRequest::Reserve { operation, .. } => {
                records.reserve(scope, operation).await
            }
            ReservationRequest::ReadReceipt { operation, .. } => {
                records.read_reservation_receipt(scope, operation).await
            }
            ReservationRequest::Identify { .. } => unreachable!("checked reservation action"),
        }
        .map_err(ReservationError::Transport)
    }
}

struct SameBearer<V> {
    vault: V,
    admitted: Mutex<Option<[u8; 32]>>,
}

impl<V: Vault> Vault for SameBearer<V> {
    fn read(&self, key: &str) -> Result<Option<[u8; 32]>, Reason> {
        let Some(secret) = self.vault.read(key)? else {
            return Ok(None);
        };
        // Identity and reservation are separate HTTP exchanges. Do not send under a replaced session.
        let fingerprint = Sha256::digest(secret).into();
        let mut admitted = self.admitted.lock().map_err(|_| Reason::Storage)?;
        if *admitted.get_or_insert(fingerprint) != fingerprint {
            return Err(Reason::SessionExpired);
        }
        Ok(Some(secret))
    }

    fn write(&self, key: &str, secret: &[u8; 32]) -> Result<(), Reason> {
        self.vault.write(key, secret)
    }
    fn remove(&self, key: &str) -> Result<(), Reason> {
        self.vault.remove(key)
    }
}

enum Step {
    Prepare(PendingMutation),
    Dispatch(PendingMutation),
    Return(ReservationState),
}

async fn coordinate(
    data: &Path,
    binding: Uuid,
    owner: ReservationOwner,
    attempt: ReservationAttempt,
    transport: &impl ReservationTransport,
) -> Result<ReservationState, ReservationError> {
    let data = data.to_owned();
    let lease = transport.binding_lease();
    let load_lease = lease.clone();
    let (journal, step) = tokio::task::spawn_blocking(move || {
        let _lease = load_lease;
        let journal = MutationJournal::open(&data, binding)?;
        let step = plan(
            &journal,
            journal.reservation_state()?,
            binding,
            owner,
            attempt,
        )?;
        Ok::<_, ReservationError>((journal, step))
    })
    .await
    .map_err(|_| ReservationError::Worker)??;
    let journal = Arc::new(journal);
    let (original, receipt) = match step {
        Step::Prepare(original) => {
            let operation = original.key().operation;
            let original = Arc::new(original);
            let preparation = Arc::clone(&original);
            let pending = Arc::clone(&journal);
            let setup_lease = lease.clone();
            let prepare = move || {
                let _lease = setup_lease;
                match prepare_new(&pending, &preparation, binding, owner) {
                    Ok(None) => ControlFlow::Continue(()),
                    Ok(Some(state)) => ControlFlow::Break(Ok(state)),
                    Err(error) => ControlFlow::Break(Err(error)),
                }
            };
            match transport.start(owner, operation, prepare).await? {
                ControlFlow::Continue(receipt) => (original, receipt),
                ControlFlow::Break(state) => return Ok(state),
            }
        }
        Step::Dispatch(original) => {
            let lookup = matches!(attempt, ReservationAttempt::Lookup).then(|| {
                ReservationRequest::ReadReceipt {
                    scope: owner.scope(),
                    operation: original.key().operation,
                }
                .encode()
            });
            let receipt = transport
                .exchange(owner, lookup.as_deref().unwrap_or_else(|| original.body()))
                .await?;
            (Arc::new(original), receipt)
        }
        Step::Return(state) => return Ok(state),
    };
    let operation = original.key().operation;
    if receipt == ReservationReceipt::NotRecorded {
        return tokio::task::spawn_blocking(move || {
            let _lease = lease;
            // Another caller may have recorded a terminal outcome while this lookup was in flight.
            match plan(
                &journal,
                journal.reservation_state()?,
                binding,
                owner,
                ReservationAttempt::Start(operation),
            )? {
                Step::Return(state) => Ok(state),
                _ => Err(ReservationError::Conflict),
            }
        })
        .await
        .map_err(|_| ReservationError::Worker)?;
    }
    let canonical = ReservationResponse::Receipt(receipt)
        .encode(owner.request(operation))
        .map_err(|_| ReservationError::InvalidRecord)?;
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        journal.record_reservation_receipt(&original, &canonical)
    })
    .await
    .map_err(|_| ReservationError::Worker)??;
    Ok(ReservationState::Resolved { operation, receipt })
}

fn prepare_new(
    journal: &MutationJournal,
    original: &PendingMutation,
    binding: Uuid,
    owner: ReservationOwner,
) -> Result<Option<ReservationState>, ReservationError> {
    let Some(state) = journal.prepare_reservation(original)? else {
        return Ok(None);
    };
    match plan(
        journal,
        state,
        binding,
        owner,
        ReservationAttempt::Start(original.key().operation),
    )? {
        Step::Return(state) => Ok(Some(state)),
        _ => Err(ReservationError::Conflict),
    }
}

fn plan(
    journal: &MutationJournal,
    state: ReservationJournalState,
    binding: Uuid,
    owner: ReservationOwner,
    attempt: ReservationAttempt,
) -> Result<Step, ReservationError> {
    match state {
        ReservationJournalState::Resolved { key, body } => {
            check_selection(owner, key, attempt)?;
            let Ok(ReservationResponse::Receipt(receipt)) =
                ReservationResponse::decode(owner.request(key.operation), &body)
            else {
                return Err(ReservationError::InvalidRecord);
            };
            let original = owner.mutation(binding, key.operation)?;
            journal.record_reservation_receipt(&original, &body)?;
            Ok(Step::Return(ReservationState::Resolved {
                operation: key.operation,
                receipt,
            }))
        }
        ReservationJournalState::Pending(existing) => {
            let key = existing.key();
            check_selection(owner, key, attempt)?;
            if owner.request(key.operation).encode() != existing.body() {
                return Err(ReservationError::InvalidRecord);
            }
            if matches!(attempt, ReservationAttempt::Start(_)) {
                return Ok(Step::Return(ReservationState::Pending(key.operation)));
            }
            Ok(Step::Dispatch(existing))
        }
        ReservationJournalState::Empty => {
            let ReservationAttempt::Start(operation) = attempt else {
                return Ok(Step::Return(ReservationState::Idle));
            };
            Ok(Step::Prepare(owner.mutation(binding, operation)?))
        }
    }
}

fn check_selection(
    owner: ReservationOwner,
    key: MutationKey,
    attempt: ReservationAttempt,
) -> Result<(), ReservationError> {
    if owner.key(key.operation) != key {
        return Err(ReservationError::ScopeMismatch);
    }
    if matches!(attempt, ReservationAttempt::Start(other) if other != key.operation) {
        return Err(ReservationError::Conflict);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
