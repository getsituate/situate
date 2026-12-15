//! Wire records for the proposed Situate sync v1 protocol.
//! The default build is keyless. The `verify` feature enables log verification;
//! `client` also enables entry signing, pairing envelopes and content encryption.

#![forbid(unsafe_code)]

mod account_email;
mod assembled_pack;
#[cfg(feature = "client")]
pub mod assembly;
mod cbor;
#[cfg(feature = "client")]
mod client;
mod copy_catalog_wire;
mod copy_management_wire;
mod creator_log_wire;
mod download_lease_wire;
mod genesis_wire;
mod labels_wire;
mod log;
#[cfg(feature = "client")]
pub mod manifest;
mod pairing;
#[cfg(feature = "client")]
pub mod pairing_envelope;
mod pairing_evidence;
#[cfg(feature = "verify")]
mod pairing_mailbox;
mod pairing_wire;
mod publication_wire;
#[cfg(feature = "client")]
mod recovery;
mod recovery_admission_wire;
mod recovery_challenge;
mod recovery_replacement_wire;
mod recovery_wire;
mod reservation_wire;
mod restart_verification_wire;
mod restart_wire;
mod scope;
mod staged_unit_wire;
mod unit;
#[cfg(feature = "verify")]
mod verify;

#[cfg(test)]
mod tests;

pub use account_email::canonical_account_email;
pub use assembled_pack::AuthenticatedPack;
#[cfg(feature = "client")]
pub use client::{SealedUnit, open, seal};
pub use copy_catalog_wire::{
    CopyCatalogPage, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus,
    MAX_COPY_CATALOG_BYTES, MAX_COPY_CATALOG_DEVICES,
};
pub use copy_management_wire::{CopyManagementAction, CopyManagementReply, CopyManagementRequest};
pub use creator_log_wire::{CreatorLogPage, MAX_CREATOR_LOG_PAGE_BYTES};
pub use download_lease_wire::{DownloadLease, DownloadLeaseRequest};
pub use genesis_wire::{
    EntryReceipt, GenesisReceipt, GenesisRequest, GenesisSubmission, MAX_GENESIS_REQUEST_BYTES,
    ProvisionalLogRequest,
};
pub use labels_wire::{LabelRequest, Labels, MAX_LABEL_IDS, MAX_LABEL_REPLY_BYTES};
pub use log::{
    DeviceRecord, EntryBody, GenesisAttachment, Head, MAX_LOG_ITEM_BYTES, MAX_PAYLOAD_REFS,
    RECOVERY_CIPHERTEXT_BYTES, RecoveryAttachment, RecoveryRecord, RestartBinding, SignedEntry,
    Transition,
};
pub use pairing::{
    PAIRING_LIFETIME_SECONDS, PairingComparison, PairingContext, PairingRole, PairingTranscript,
    PairingView,
};
pub use pairing_evidence::{PairingApproval, PairingEnvelope, PairingProof};
#[cfg(feature = "verify")]
pub use pairing_mailbox::PairingMailbox;
pub use pairing_wire::{
    MAX_PAIRING_REQUEST_BYTES, PairingAction, PairingCancellationReceipt, PairingLogRequest,
    PairingPhase, PairingRequest, PairingResponse, PairingValue,
};
pub use publication_wire::{MAX_PUBLICATION_REQUEST_BYTES, PublicationRequest};
#[cfg(feature = "client")]
pub use recovery::{
    LocalRecoveryRecipient, OpenedRecovery, PendingRecoveryReplacement, ReceivedRecoveryChallenge,
    RecoveryEnvelope, RecoveryKey, RecoveryProofError, create_recovery, open_recovery,
};
pub use recovery_admission_wire::{MAX_RECOVERY_ADMISSION_REQUEST_BYTES, RecoveryAdmissionRequest};
pub use recovery_challenge::RecoveryChallenge;
pub use recovery_replacement_wire::{
    MAX_RECOVERY_REPLACEMENT_REQUEST_BYTES, RecoveryReplacementRequest,
};
pub use recovery_wire::{
    MAX_RECOVERY_LOG_BYTES, MAX_RECOVERY_OPENING_BYTES, OpenRecoveryRequest, RecoveryLogPage,
    RecoveryLogRequest, RecoveryOpening,
};
pub use reservation_wire::{
    AccountScope, ReservationReceipt, ReservationRejection, ReservationRequest,
    ReservationResponse, SessionIdentity,
};
pub use restart_verification_wire::{
    ManagementCode, RestartTarget, RestartVerificationReply, RestartVerificationRequest,
    VerificationDeadline, VerificationState,
};
pub use restart_wire::{RestartAction, RestartReceipt, RestartRequest};
pub use scope::{Scope, UuidV4};
pub use staged_unit_wire::{
    MAX_RETAINED_UNIT_RESPONSE_BYTES, MAX_STAGED_UNIT_REQUEST_BYTES, RetainedUnitRequest,
    StagedUnitRequest,
};
pub use unit::{Digest, Id, MAX_UNIT_BYTES, ParsedUnit, UnitHeader, UnitPosition, UnitRef};
#[cfg(feature = "client")]
pub use verify::VerifiedManifestHead;
#[cfg(feature = "verify")]
pub use verify::{
    LogPin, MAX_LOG_COUNTER, MAX_LOG_PUBLICATIONS, MAX_LOG_ROSTER, OperationBinding,
    PairingAdmissionContext, PublicationByteBudget, PublicationRoute, RecoveryAdmissionContext,
    RecoveryReplacementContext, ReturningLog, VerifiedLog,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidCbor,
    InvalidUuid,
    InvalidHeader,
    InvalidLength,
    PlaintextTooLarge,
    UnitIdMismatch,
    EpochMismatch,
    HeaderMismatch,
    DigestMismatch,
    Randomness,
    Encryption,
    Authentication,
    LogItemTooLarge,
    LogCapacityExceeded,
    TooManyPayloadRefs,
    PublicationBudgetExceeded,
    UnsupportedEntryKind,
    InvalidPredecessor,
    PinNotReached,
    PinMismatch,
    InvalidSigner,
    InvalidPublicKey,
    InvalidSignature,
    InvalidRecord,
    InvalidHead,
    RestartMismatch,
    DuplicateOperation,
    DuplicateRecoveryChallenge,
    RecoveryChallengeMismatch,
    RecoveryChallengeExpired,
    RecoveryUnavailable,
    DuplicateRevision,
    MissingUnit,
    PairingViewMismatch,
    PairingRoleMismatch,
    PairingPhaseOutOfOrder,
    PairingPhaseConflict,
    PairingOpeningMismatch,
    PairingStopped,
    DuplicatePairingAttempt,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidCbor => "invalid or noncanonical CBOR",
            Self::InvalidUuid => "invalid UUIDv4",
            Self::InvalidHeader => "invalid unit header",
            Self::InvalidLength => "invalid unit length",
            Self::PlaintextTooLarge => "unit plaintext exceeds the size limit",
            Self::UnitIdMismatch => "unexpected unit ID",
            Self::EpochMismatch => "unexpected unit epoch",
            Self::HeaderMismatch => "unexpected unit header",
            Self::DigestMismatch => "unit digest mismatch",
            Self::Randomness => "failed to generate random bytes",
            Self::Encryption => "encryption failed",
            Self::Authentication => "authentication failed",
            Self::LogItemTooLarge => "log item exceeds the size limit",
            Self::LogCapacityExceeded => "log exceeds the entry, publication or roster limit",
            Self::TooManyPayloadRefs => "publication head exceeds the payload reference limit",
            Self::PublicationBudgetExceeded => "publication exceeds the ciphertext byte budget",
            Self::UnsupportedEntryKind => "unsupported log entry kind",
            Self::InvalidPredecessor => "log entry does not extend the expected predecessor",
            Self::PinNotReached => "log does not reach the saved checkpoint",
            Self::PinMismatch => "log does not match the saved checkpoint",
            Self::InvalidSigner => "unexpected log entry signer",
            Self::InvalidPublicKey => "invalid public key encoding",
            Self::InvalidSignature => "signature verification failed",
            Self::InvalidRecord => "recovery record does not match the entry or attachment",
            Self::InvalidHead => "invalid publication head references",
            Self::RestartMismatch => "publication or genesis does not match the restart binding",
            Self::DuplicateOperation => "log operation is already bound",
            Self::DuplicateRecoveryChallenge => "another admission used this recovery challenge",
            Self::RecoveryChallengeMismatch => {
                "recovery challenge does not match the stored challenge"
            }
            Self::RecoveryChallengeExpired => "recovery challenge expired",
            Self::RecoveryUnavailable => {
                "the copy or device is not eligible for recovery admission"
            }
            Self::DuplicateRevision => "revision is already in the log",
            Self::MissingUnit => "publication unit is missing",
            Self::PairingViewMismatch => "pairing scope or context changed",
            Self::PairingRoleMismatch => "unexpected device for pairing role",
            Self::PairingPhaseOutOfOrder => "a required earlier pairing phase is missing",
            Self::PairingPhaseConflict => "pairing phase value changed",
            Self::PairingOpeningMismatch => "pairing salt does not match its commitment",
            Self::PairingStopped => "pairing transcript is no longer active",
            Self::DuplicatePairingAttempt => "another admission used this pairing attempt",
        })
    }
}

impl std::error::Error for Error {}
