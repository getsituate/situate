use std::{io, path::Path};

use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest as _, Sha256};
use situate_core::sync_mutation_journal::{
    MutationJournal, MutationKey, PendingMutation, Resolution,
};
use situate_sync_protocol::{
    CopyManagementAction, CopyManagementReply, CopyManagementRequest, Id, ManagementCode,
    ReservationRejection, Scope, UuidV4, VerificationDeadline,
};
use uuid::Uuid;

use super::records::{RecordError, Records};

#[cfg(any(test, target_os = "macos"))]
mod catalog;
#[cfg(any(test, target_os = "macos"))]
pub(in crate::sync_account) use catalog::eligible_devices;
#[cfg(target_os = "macos")]
mod chooser_deletion;
#[cfg(target_os = "macos")]
pub(in crate::sync_account) use chooser_deletion::lookup_chooser_deletion;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ManagementSelection {
    pub(crate) scope: Scope,
    pub(crate) actor: UuidV4,
    journal: JournalKind,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum JournalKind {
    Workspace,
    ChooserFence,
    ChooserDeletion,
}

impl ManagementSelection {
    pub(crate) fn new(scope: Scope, actor: UuidV4) -> Self {
        Self {
            scope,
            actor,
            journal: JournalKind::Workspace,
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn for_chooser_deletion(self) -> Self {
        Self {
            journal: JournalKind::ChooserDeletion,
            ..self
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn for_chooser_fence(self) -> Self {
        Self {
            journal: JournalKind::ChooserFence,
            ..self
        }
    }

    fn accepts(self, action: CopyManagementAction) -> bool {
        match self.journal {
            JournalKind::Workspace => true,
            JournalKind::ChooserFence => action == CopyManagementAction::Fence,
            JournalKind::ChooserDeletion => action == CopyManagementAction::Delete,
        }
    }

    fn binding(self) -> Uuid {
        let domain: &[u8] = match self.journal {
            JournalKind::Workspace => b"situate/native/copy-management/v1\0",
            JournalKind::ChooserFence => b"situate/native/chooser-fence/v1\0",
            JournalKind::ChooserDeletion => {
                return chooser_deletion_binding(
                    self.scope.service,
                    self.scope.account,
                    self.actor,
                );
            }
        };
        let hash = Sha256::new()
            .chain_update(domain)
            .chain_update(self.scope.encode())
            .chain_update(self.actor.as_bytes())
            .finalize();
        Uuid::from_bytes(hash[..16].try_into().expect("SHA-256 prefix"))
    }

    fn key(self, action: CopyManagementAction, operation: Id) -> MutationKey {
        MutationKey {
            action: action as u8,
            operation,
            service: self.scope.service,
            account: Uuid::from_bytes(*self.scope.account.as_bytes()),
            copy: Some(Uuid::from_bytes(*self.scope.copy.as_bytes())),
            device: Uuid::from_bytes(*self.actor.as_bytes()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum ManagementError {
    InvalidIntent,
    Pending,
    RandomUnavailable,
    Storage(io::Error),
    Transport(RecordError),
}

impl From<io::Error> for ManagementError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::AlreadyExists {
            Self::Pending
        } else {
            Self::Storage(error)
        }
    }
}

impl From<RecordError> for ManagementError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

pub(crate) struct DeletionChallenge {
    selection: ManagementSelection,
    deadline: VerificationDeadline,
}

impl DeletionChallenge {
    pub(crate) fn deadline(&self) -> VerificationDeadline {
        self.deadline
    }
}

pub(crate) struct VerifiedDeletion {
    selection: ManagementSelection,
    verification: Id,
}

pub(crate) struct ConfirmedManagement {
    actor: UuidV4,
    request: CopyManagementRequest,
}

impl ConfirmedManagement {
    pub(crate) fn fence(
        selection: ManagementSelection,
        device: UuidV4,
    ) -> Result<Self, ManagementError> {
        if !selection.accepts(CopyManagementAction::Fence) {
            return Err(ManagementError::InvalidIntent);
        }
        let operation = random_operation()?;
        Ok(Self {
            actor: selection.actor,
            request: CopyManagementRequest::Fence {
                scope: selection.scope,
                operation,
                target: device,
            },
        })
    }

    pub(crate) fn delete(
        selection: ManagementSelection,
        verified: VerifiedDeletion,
    ) -> Result<Self, ManagementError> {
        if verified.selection != selection || !selection.accepts(CopyManagementAction::Delete) {
            return Err(ManagementError::InvalidIntent);
        }
        let operation = random_operation()?;
        Ok(Self {
            actor: selection.actor,
            request: CopyManagementRequest::Delete {
                scope: selection.scope,
                operation,
                verification: verified.verification,
            },
        })
    }

    #[cfg(test)]
    pub(in crate::sync_account) fn operation(&self) -> Id {
        mutation(self.request).unwrap().1.operation
    }
}

pub(crate) enum ManagementAttempt {
    Confirm(ConfirmedManagement),
    Lookup,
    RetryOriginal { operation: Id },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ManagementIntent {
    Fence { device: UuidV4 },
    Delete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ManagementOperation {
    pub(crate) intent: ManagementIntent,
    pub(crate) operation: Id,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ManagementResult {
    Committed,
    Rejected(ReservationRejection),
}

pub(crate) enum ManagementState {
    Idle,
    Pending(ManagementOperation),
    Resolved(Box<ManagementReceipt>),
}

pub(crate) struct ManagementReceipt {
    selection: ManagementSelection,
    original: PendingMutation,
    operation: ManagementOperation,
    result: ManagementResult,
}

impl ManagementReceipt {
    pub(crate) fn operation(&self) -> ManagementOperation {
        self.operation
    }

    pub(crate) fn result(&self) -> ManagementResult {
        self.result
    }

    /// Acknowledge only after the outcome is handled. Until then, a lost reply or process exit
    /// can be reconciled using the original operation, including after a deletion tombstone.
    pub(crate) async fn acknowledge(self, data: &Path) -> Result<(), ManagementError> {
        let data = data.to_owned();
        tokio::task::spawn_blocking(move || {
            let journal = MutationJournal::open(&data, self.selection.binding())?;
            journal.resolve(
                &self.original,
                match self.result {
                    ManagementResult::Committed => Resolution::ConfirmedManagementReceipt,
                    ManagementResult::Rejected(_) => Resolution::AuthorizedTerminalRejection,
                },
            )?;
            Ok(())
        })
        .await
        .map_err(|_| RecordError::LocalStorage)?
    }
}

pub(crate) async fn request_deletion_code(
    records: Records<'_>,
    data: &Path,
    selection: ManagementSelection,
) -> Result<DeletionChallenge, ManagementError> {
    let records = records
        .select_owner(selection.scope, selection.actor)
        .await?;
    require_idle(&records, data, selection).await?;
    let deadline = records.request_deletion_code(selection.scope).await?;
    Ok(DeletionChallenge {
        selection,
        deadline,
    })
}

pub(crate) async fn verify_deletion_code(
    records: Records<'_>,
    data: &Path,
    challenge: &DeletionChallenge,
    code: ManagementCode,
) -> Result<VerifiedDeletion, ManagementError> {
    let selection = challenge.selection;
    let records = records
        .select_owner(selection.scope, selection.actor)
        .await?;
    require_idle(&records, data, selection).await?;
    let verification = challenge.deadline.transaction;
    records
        .check_deletion_code(selection.scope, verification, code)
        .await?;
    Ok(VerifiedDeletion {
        selection,
        verification,
    })
}

/// `data` is device-local application storage, not a workspace path.
pub(crate) async fn manage_copy(
    records: Records<'_>,
    data: &Path,
    selection: ManagementSelection,
    attempt: ManagementAttempt,
) -> Result<ManagementState, ManagementError> {
    let records = records
        .select_owner(selection.scope, selection.actor)
        .await?;
    let (journal, pending) = load_pending(&records, data, selection).await?;
    let (original, lookup) = match attempt {
        ManagementAttempt::Lookup => match pending {
            Some(original) => (original, true),
            None => return Ok(ManagementState::Idle),
        },
        ManagementAttempt::RetryOriginal { operation } => {
            let original = pending.ok_or(ManagementError::InvalidIntent)?;
            if original.key().operation != operation {
                return Err(ManagementError::InvalidIntent);
            }
            (original, false)
        }
        ManagementAttempt::Confirm(confirmation) => {
            if confirmation.actor != selection.actor
                || confirmation.request.scope() != selection.scope
            {
                return Err(ManagementError::InvalidIntent);
            }
            if pending.is_some() {
                return Err(ManagementError::Pending);
            }
            let (action, operation) = mutation(confirmation.request)?;
            let original = PendingMutation::new(
                selection.binding(),
                selection.key(action, operation.operation),
                confirmation.request.encode(),
            )?;
            let original = records
                .prepare_selected(move || {
                    journal.prepare(&original)?;
                    Ok::<_, io::Error>(original)
                })
                .await??;
            (original, false)
        }
    };
    let (request, action, operation) = decode_pending(selection, &original)?;
    let reply = if lookup {
        records
            .read_management_receipt(selection.scope, action, operation.operation)
            .await?
    } else {
        records
            .post_management_packet(request, original.body().to_vec())
            .await?
    };
    let result = match reply {
        CopyManagementReply::Committed => ManagementResult::Committed,
        CopyManagementReply::Rejected(reason) => ManagementResult::Rejected(reason),
        CopyManagementReply::NotRecorded => return Ok(ManagementState::Pending(operation)),
        CopyManagementReply::VerificationIssued(_) => return Err(ManagementError::InvalidIntent),
    };
    Ok(ManagementState::Resolved(Box::new(ManagementReceipt {
        selection,
        original,
        operation,
        result,
    })))
}

fn chooser_deletion_binding(service: Id, account: UuidV4, actor: UuidV4) -> Uuid {
    let hash = Sha256::new()
        .chain_update(b"situate/native/chooser-deletion/v1\0")
        .chain_update(service)
        .chain_update(account.as_bytes())
        .chain_update(actor.as_bytes())
        .finalize();
    Uuid::from_bytes(hash[..16].try_into().expect("SHA-256 prefix"))
}

fn random_operation() -> Result<Id, ManagementError> {
    let mut operation = [0; 32];
    SystemRandom::new()
        .fill(&mut operation)
        .map_err(|_| ManagementError::RandomUnavailable)?;
    Ok(operation)
}

fn decode_pending(
    selection: ManagementSelection,
    original: &PendingMutation,
) -> Result<
    (
        CopyManagementRequest,
        CopyManagementAction,
        ManagementOperation,
    ),
    ManagementError,
> {
    let request = CopyManagementRequest::decode(original.body())
        .map_err(|_| ManagementError::InvalidIntent)?;
    let (action, operation) = mutation(request)?;
    if request.scope() != selection.scope
        || !selection.accepts(action)
        || original.key() != selection.key(action, operation.operation)
        || request.encode() != original.body()
    {
        return Err(ManagementError::InvalidIntent);
    }
    Ok((request, action, operation))
}

fn mutation(
    request: CopyManagementRequest,
) -> Result<(CopyManagementAction, ManagementOperation), ManagementError> {
    let (action, operation, intent) = match request {
        CopyManagementRequest::Fence {
            operation, target, ..
        } => (
            CopyManagementAction::Fence,
            operation,
            ManagementIntent::Fence { device: target },
        ),
        CopyManagementRequest::Delete { operation, .. } => (
            CopyManagementAction::Delete,
            operation,
            ManagementIntent::Delete,
        ),
        _ => return Err(ManagementError::InvalidIntent),
    };
    Ok((action, ManagementOperation { intent, operation }))
}

async fn require_idle(
    records: &Records<'_>,
    data: &Path,
    selection: ManagementSelection,
) -> Result<(), ManagementError> {
    if load_pending(records, data, selection).await?.1.is_some() {
        return Err(ManagementError::Pending);
    }
    Ok(())
}

async fn load_pending(
    records: &Records<'_>,
    data: &Path,
    selection: ManagementSelection,
) -> Result<(MutationJournal, Option<PendingMutation>), ManagementError> {
    let data = data.to_owned();
    records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&data, selection.binding())?;
            let pending = journal.pending()?;
            Ok((journal, pending))
        })
        .await?
}
