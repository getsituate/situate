use std::collections::{HashMap, HashSet};
use std::num::NonZeroU64;

use curve25519_dalek::edwards::CompressedEdwardsY;
use ring::signature::{ED25519, UnparsedPublicKey};

use crate::{
    DeviceRecord, Digest, EntryBody, Error, GenesisAttachment, Head, Id, PairingMailbox,
    PairingView, ParsedUnit, RecoveryAttachment, RecoveryChallenge, RecoveryRecord, RestartBinding,
    Scope, SessionIdentity, SignedEntry, Transition, UnitPosition, UnitRef, UuidV4,
};

const INITIAL_GENERATION: NonZeroU64 = NonZeroU64::MIN;

/// Pilot roster ceiling, matching the account device limit.
pub const MAX_LOG_ROSTER: usize = 64;
/// Publication counters are stored in PostgreSQL BIGINT columns.
pub const MAX_LOG_COUNTER: u64 = i64::MAX as u64;

/// Maximum aggregate ciphertext bytes in a publication, including the manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicationByteBudget(u64);

impl PublicationByteBudget {
    pub const fn new(max_bytes: u64) -> Self {
        Self(max_bytes)
    }

    fn check(self, head: &Head) -> Result<(), Error> {
        std::iter::once(head.manifest())
            .chain(head.payload())
            .try_fold(0_u64, |total, unit| {
                total
                    .checked_add(unit.byte_length() as u64)
                    .filter(|&bytes| bytes <= self.0)
                    .ok_or(Error::PublicationBudgetExceeded)
            })?;
        Ok(())
    }
}

type PublicKey = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationBinding {
    Unused,
    AlreadyBound,
}

impl OperationBinding {
    fn require_unused(self) -> Result<(), Error> {
        match self {
            Self::Unused => Ok(()),
            Self::AlreadyBound => Err(Error::DuplicateOperation),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicationRoute {
    Ordinary,
    RestartCutover(RestartBinding),
}

/// Commit-time facts from the service, not from the submitted entry. The
/// stored challenge must be pending and loaded under the same scope and caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryAdmissionContext {
    pub caller: SessionIdentity,
    pub operation: OperationBinding,
    pub stored_challenge: RecoveryChallenge,
    pub now: u64,
    pub copy_current: bool,
    pub cut_open: bool,
    pub candidate_eligible: bool,
}

/// Authorization facts loaded in the commit transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryReplacementContext {
    pub caller: SessionIdentity,
    pub operation: OperationBinding,
    pub copy_current: bool,
    pub cut_open: bool,
}

/// Pending mailbox and authorization facts loaded under the same copy in the
/// commit transaction. Cancelled or consumed attempts must not be supplied.
pub struct PairingAdmissionContext<'a> {
    pub caller: SessionIdentity,
    pub operation: OperationBinding,
    pub pending_mailbox: &'a PairingMailbox,
    pub now: u64,
    pub copy_current: bool,
    pub cut_open: bool,
    pub candidate_eligible: bool,
}

/// Exact checkpoint loaded from trusted local state for this scope and genesis key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogPin {
    pub counter: u64,
    pub hash: Digest,
}

/// Replays a returning copy without exposing its head or permitting admission
/// until the saved checkpoint has been verified.
pub struct ReturningLog {
    log: VerifiedLog,
    pin: LogPin,
}

impl ReturningLog {
    pub fn from_genesis(
        scope: Scope,
        genesis_key: PublicKey,
        pin: LogPin,
        entry: &SignedEntry,
        record: RecoveryRecord,
    ) -> Result<Self, Error> {
        if pin.counter > MAX_LOG_COUNTER {
            return Err(Error::LogCapacityExceeded);
        }
        let log = VerifiedLog::from_genesis(scope, genesis_key, entry, record)?;
        if pin.counter == 0 && pin.hash != log.tip {
            return Err(Error::PinMismatch);
        }
        Ok(Self { log, pin })
    }

    pub fn replay(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        self.replay_item(entry, None)
    }

    pub fn replay_item(
        &mut self,
        entry: &SignedEntry,
        descriptor: Option<RecoveryRecord>,
    ) -> Result<(), Error> {
        let counter = NonZeroU64::new(entry.body().counter()).ok_or(Error::UnsupportedEntryKind)?;
        self.check_pin(entry, counter)?;
        self.log.replay_item(entry, descriptor)
    }

    pub fn replay_publication(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        let Transition::Publication { counter, .. } = &entry.body().transition else {
            return Err(Error::InvalidPredecessor);
        };
        self.check_pin(entry, *counter)?;
        self.log.replay_publication(entry)
    }

    pub fn replay_recovery_admission(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        let Transition::RecoveryAdmission { counter, .. } = &entry.body().transition else {
            return Err(Error::InvalidPredecessor);
        };
        self.check_pin(entry, *counter)?;
        self.log.replay_recovery_admission(entry)
    }

    fn check_pin(&self, entry: &SignedEntry, counter: NonZeroU64) -> Result<(), Error> {
        if counter.get() == self.pin.counter && entry.hash(&self.log.scope) != self.pin.hash {
            return Err(Error::PinMismatch);
        }
        Ok(())
    }

    /// Call after replaying the offered chain. A valid shorter prefix is not ready.
    pub fn finish(self) -> Result<VerifiedLog, Error> {
        if self.log.counter < self.pin.counter {
            return Err(Error::PinNotReached);
        }
        Ok(self.log)
    }
}

/// The signed head and its predecessor at a verified log's current tip.
#[cfg(feature = "client")]
pub struct VerifiedManifestHead<'a> {
    log: &'a VerifiedLog,
    head: &'a Head,
}

#[cfg(feature = "client")]
impl VerifiedManifestHead<'_> {
    pub fn git_target(&self) -> Option<[u8; 20]> {
        self.head.git_target()
    }

    pub(crate) fn binding(&self) -> (&Scope, NonZeroU64, &Head, Option<Id>) {
        (
            &self.log.scope,
            self.log.record.epoch,
            self.head,
            self.log.parent_revision,
        )
    }

    pub(crate) fn payload_origin(&self, unit: &UnitRef) -> Option<Id> {
        self.log.payload_origin(unit)
    }
}

/// The authenticated projection of a same-scope chain through kinds 0–4.
/// Verification does not prove freshness, a service commit, or usable content.
pub struct VerifiedLog {
    scope: Scope,
    creator: DeviceRecord,
    restart: Option<RestartBinding>,
    record: RecoveryRecord,
    counter: u64,
    tip: Digest,
    head: Option<Head>,
    #[cfg(feature = "client")]
    parent_revision: Option<Id>,
    roster: Vec<DeviceRecord>,
    recovery_challenges: HashSet<Id>,
    pairing_attempts: HashSet<Id>,
    replacement_operations: HashSet<(UuidV4, Id)>,
    recovery_record_ids: HashSet<Id>,
    publication_operations: HashSet<(UuidV4, Id)>,
    revisions: HashSet<Id>,
    payload_history: HashMap<Id, (UnitRef, Id)>,
    manifests: HashMap<Id, (UnitRef, Id)>,
    #[cfg(feature = "client")]
    git_targets: Vec<[u8; 20]>,
}

impl VerifiedLog {
    /// `genesis_key` must come from independent trust, not from `entry`.
    /// Use `ReturningLog` instead when a saved checkpoint must be enforced.
    /// Historical log reads require only the public record descriptor.
    pub fn from_genesis(
        scope: Scope,
        genesis_key: PublicKey,
        entry: &SignedEntry,
        record: RecoveryRecord,
    ) -> Result<Self, Error> {
        let EntryBody {
            actor, transition, ..
        } = entry.body();
        let Transition::Genesis {
            creator,
            record_hash,
            restart,
        } = transition
        else {
            return Err(Error::InvalidPredecessor);
        };
        if *actor != creator.device || genesis_key != creator.signing_key {
            return Err(Error::InvalidSigner);
        }
        if restart.is_some_and(|binding| binding.old_copy == scope.copy) {
            return Err(Error::RestartMismatch);
        }
        if record.epoch != INITIAL_GENERATION
            || record.generation != INITIAL_GENERATION
            || record.hash(&scope) != *record_hash
        {
            return Err(Error::InvalidRecord);
        }
        check_x25519_encoding(creator.hpke_key)?;
        // The descriptor carries a proof key, but does not establish possession or
        // verify an Ed25519 proof. Recovery admission must do that separately.
        check_ed25519_key(record.recovery_key)?;
        verify_signature(
            &genesis_key,
            &entry.body().signing_bytes(&scope),
            entry.signature(),
        )?;
        Ok(Self {
            scope,
            creator: *creator,
            restart: *restart,
            record,
            counter: 0,
            tip: entry.hash(&scope),
            head: None,
            #[cfg(feature = "client")]
            parent_revision: None,
            roster: vec![*creator],
            recovery_challenges: HashSet::new(),
            pairing_attempts: HashSet::new(),
            replacement_operations: HashSet::new(),
            recovery_record_ids: HashSet::from([record.id]),
            publication_operations: HashSet::new(),
            revisions: HashSet::new(),
            payload_history: HashMap::new(),
            manifests: HashMap::new(),
            #[cfg(feature = "client")]
            git_targets: Vec::new(),
        })
    }

    /// Check a new submission, not a retry. The caller must supply the unused
    /// authenticated reservation and scoped operation status, including any
    /// terminal rejection. No reservation is changed here.
    pub fn admit_genesis(
        scope: Scope,
        genesis_key: PublicKey,
        caller: UuidV4,
        reserved_restart: Option<RestartBinding>,
        operation: OperationBinding,
        entry: &SignedEntry,
        attachment: GenesisAttachment<'_>,
    ) -> Result<Self, Error> {
        operation.require_unused()?;
        if caller != entry.body().actor {
            return Err(Error::InvalidSigner);
        }
        let log = Self::from_genesis(scope, genesis_key, entry, attachment.record)?;
        if log.restart != reserved_restart {
            return Err(Error::RestartMismatch);
        }
        attachment.verify_ciphertext(&scope)?;
        Ok(log)
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn tip(&self) -> (u64, Digest) {
        (self.counter, self.tip)
    }

    pub fn creator(&self) -> &DeviceRecord {
        &self.creator
    }

    /// Signed members in device ID order.
    pub fn roster(&self) -> &[DeviceRecord] {
        &self.roster
    }

    pub fn device(&self, id: UuidV4) -> Option<&DeviceRecord> {
        self.roster
            .binary_search_by(|record| record.device.as_bytes().cmp(id.as_bytes()))
            .ok()
            .map(|index| &self.roster[index])
    }

    pub fn record(&self) -> &RecoveryRecord {
        &self.record
    }

    pub fn restart(&self) -> Option<RestartBinding> {
        self.restart
    }

    pub fn head(&self) -> Option<&Head> {
        self.head.as_ref()
    }

    /// Check a local proposal without treating it as a committed log entry.
    #[cfg(feature = "client")]
    pub fn check_publication_entry(&self, entry: &SignedEntry) -> Result<(), Error> {
        self.check_publication(entry).map(|_| ())
    }

    /// Published commits in signature order, excluding membership and key changes.
    #[cfg(feature = "client")]
    pub fn git_targets(&self) -> &[[u8; 20]] {
        &self.git_targets
    }

    /// Approximate retained memory, including spare table capacity. Repeated
    /// references to the same payload incur only one allocation.
    #[cfg(feature = "client")]
    pub fn cache_weight(&self) -> usize {
        fn set<T>(values: &HashSet<T>) -> usize {
            values.capacity() * (size_of::<T>() + 1)
        }
        fn map<K, V>(values: &HashMap<K, V>) -> usize {
            values.capacity() * (size_of::<(K, V)>() + 1)
        }
        let tables = set(&self.recovery_challenges)
            + set(&self.pairing_attempts)
            + set(&self.replacement_operations)
            + set(&self.recovery_record_ids)
            + set(&self.publication_operations)
            + set(&self.revisions)
            + map(&self.payload_history)
            + map(&self.manifests);
        size_of::<Self>()
            + 2 * tables
            + self.git_targets.capacity() * size_of::<[u8; 20]>()
            + self.roster.capacity() * size_of::<DeviceRecord>()
            + crate::MAX_PAYLOAD_REFS * size_of::<UnitRef>()
    }

    /// Reports membership in the verified publication chain, not whether the data is retained.
    #[cfg(feature = "client")]
    pub fn contains_revision(&self, revision: &Id) -> bool {
        self.revisions.contains(revision)
    }

    /// Returns no context until a publication has been verified. For a returning
    /// client, use the log from [`ReturningLog::finish`] to enforce its saved pin.
    #[cfg(feature = "client")]
    pub fn manifest_head(&self) -> Option<VerifiedManifestHead<'_>> {
        Some(VerifiedManifestHead {
            log: self,
            head: self.head()?,
        })
    }

    pub fn replay(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        self.replay_item(entry, None)
    }

    /// Replay the next entry using public metadata only, without today's service policy.
    pub fn replay_item(
        &mut self,
        entry: &SignedEntry,
        descriptor: Option<RecoveryRecord>,
    ) -> Result<(), Error> {
        match (&entry.body().transition, descriptor) {
            (Transition::RecoveryReplacement { .. }, Some(record)) => {
                self.replay_recovery_replacement(entry, record)
            }
            (Transition::RecoveryReplacement { .. }, None) | (_, Some(_)) => {
                Err(Error::InvalidRecord)
            }
            (Transition::Publication { .. }, None) => self.replay_publication(entry),
            (Transition::RecoveryAdmission { .. }, None) => self.replay_recovery_admission(entry),
            (Transition::PairingAdmission { .. }, None) => self.replay_pairing_admission(entry),
            _ => Err(Error::UnsupportedEntryKind),
        }
    }

    /// Check a new submission after resolving any exact retry. The caller must
    /// commit the record, ciphertext, log entry and receipt atomically.
    pub fn admit_recovery_replacement(
        &mut self,
        entry: &SignedEntry,
        attachment: RecoveryAttachment<'_>,
        context: RecoveryReplacementContext,
    ) -> Result<(), Error> {
        self.check_recovery_replacement_context(entry, attachment, context)?;
        self.replay_recovery_replacement(entry, attachment.record)
    }

    pub fn verify_recovery_replacement(
        &self,
        entry: &SignedEntry,
        attachment: RecoveryAttachment<'_>,
        context: RecoveryReplacementContext,
    ) -> Result<(), Error> {
        self.check_recovery_replacement_context(entry, attachment, context)?;
        self.check_recovery_replacement(entry, attachment.record)
            .map(|_| ())
    }

    fn check_recovery_replacement_context(
        &self,
        entry: &SignedEntry,
        attachment: RecoveryAttachment<'_>,
        context: RecoveryReplacementContext,
    ) -> Result<(), Error> {
        context.operation.require_unused()?;
        if context.caller.account != self.scope.account
            || context.caller.device != entry.body().actor
        {
            return Err(Error::InvalidSigner);
        }
        if !context.copy_current || context.cut_open {
            return Err(Error::RecoveryUnavailable);
        }
        attachment.verify_ciphertext(&self.scope)?;
        Ok(())
    }

    fn replay_recovery_replacement(
        &mut self,
        entry: &SignedEntry,
        record: RecoveryRecord,
    ) -> Result<(), Error> {
        let counter = self.check_recovery_replacement(entry, record)?;
        self.replacement_operations
            .insert((entry.body().actor, entry.body().operation));
        self.recovery_record_ids.insert(record.id);
        self.record = record;
        self.counter = counter.get();
        self.tip = entry.hash(&self.scope);
        Ok(())
    }

    fn check_recovery_replacement(
        &self,
        entry: &SignedEntry,
        record: RecoveryRecord,
    ) -> Result<NonZeroU64, Error> {
        let EntryBody {
            actor,
            operation,
            transition,
        } = entry.body();
        let Transition::RecoveryReplacement {
            counter,
            previous,
            record_hash,
        } = transition
        else {
            return Err(Error::UnsupportedEntryKind);
        };
        self.check_successor(*counter, *previous)?;
        if self.head.is_none() {
            return Err(Error::InvalidPredecessor);
        }
        let signer = self.device(*actor).ok_or(Error::InvalidSigner)?;
        if self.replacement_operations.contains(&(*actor, *operation)) {
            return Err(Error::DuplicateOperation);
        }
        if record.epoch != self.record.epoch {
            return Err(Error::EpochMismatch);
        }
        if self.record.generation.get().checked_add(1) != Some(record.generation.get())
            || record.hash(&self.scope) != *record_hash
            || self.recovery_record_ids.contains(&record.id)
        {
            return Err(Error::InvalidRecord);
        }
        check_ed25519_key(record.recovery_key)?;
        verify_signature(
            &signer.signing_key,
            &entry.body().signing_bytes(&self.scope),
            entry.signature(),
        )?;
        Ok(*counter)
    }

    fn check_successor(&self, counter: NonZeroU64, previous: Digest) -> Result<(), Error> {
        if self.counter.checked_add(1) != Some(counter.get()) || previous != self.tip {
            return Err(Error::InvalidPredecessor);
        }
        if counter.get() > MAX_LOG_COUNTER {
            return Err(Error::LogCapacityExceeded);
        }
        Ok(())
    }

    /// Validate signed-state bindings before using an attempt. The service must
    /// separately check session ownership, lifetime and cut state.
    pub fn check_pairing_view(&self, view: &PairingView) -> Result<(), Error> {
        let context = &view.context;
        if view.scope != self.scope
            || context.pin != self.tip
            || context.recovery_generation != self.record.generation
            || self.head.is_none()
        {
            return Err(Error::PairingViewMismatch);
        }
        if context.epoch != self.record.epoch {
            return Err(Error::EpochMismatch);
        }
        if self.device(context.approver.device) != Some(&context.approver) {
            return Err(Error::PairingRoleMismatch);
        }
        if self.pairing_attempts.contains(&context.attempt) {
            return Err(Error::DuplicatePairingAttempt);
        }
        self.check_admission_candidate(&context.recipient)
    }

    /// Resolve authorized exact retries first. On success only the in-memory
    /// projection advances; consume the attempt, append the entry and issue the
    /// grant and receipt together in the service's commit transaction.
    pub fn admit_pairing(
        &mut self,
        entry: &SignedEntry,
        context: PairingAdmissionContext<'_>,
    ) -> Result<(), Error> {
        self.check_pairing_context(entry, context)?;
        self.replay_pairing_admission(entry)
    }

    pub fn verify_pairing(
        &self,
        entry: &SignedEntry,
        context: PairingAdmissionContext<'_>,
    ) -> Result<(), Error> {
        self.check_pairing_context(entry, context)?;
        self.check_pairing_admission(entry).map(|_| ())
    }

    fn check_pairing_context(
        &self,
        entry: &SignedEntry,
        context: PairingAdmissionContext<'_>,
    ) -> Result<(), Error> {
        context.operation.require_unused()?;
        if context.caller.account != self.scope.account
            || context.caller.device != entry.body().actor
        {
            return Err(Error::InvalidSigner);
        }
        if !context.copy_current || context.cut_open || !context.candidate_eligible {
            return Err(Error::PairingStopped);
        }
        let Transition::PairingAdmission { approval, .. } = &entry.body().transition else {
            return Err(Error::UnsupportedEntryKind);
        };
        let mailbox = context.pending_mailbox;
        let view = mailbox.view();
        if context.now >= view.context.expires {
            return Err(Error::PairingStopped);
        }
        if view.scope != self.scope || mailbox.approval() != Some(approval.as_ref()) {
            return Err(Error::PairingViewMismatch);
        }
        Ok(())
    }

    /// Verify the signed admission at its predecessor without imposing today's
    /// expiry or needing any mailbox data. On error the roster is unchanged.
    pub fn replay_pairing_admission(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        let (counter, context) = self.check_pairing_admission(entry)?;
        self.pairing_attempts.insert(context.attempt);
        self.apply_admission(entry, counter, context.recipient);
        Ok(())
    }

    fn check_pairing_admission(
        &self,
        entry: &SignedEntry,
    ) -> Result<(NonZeroU64, crate::PairingContext), Error> {
        let EntryBody {
            actor,
            operation,
            transition,
        } = entry.body();
        let Transition::PairingAdmission {
            counter,
            previous,
            approval,
            proof,
        } = transition
        else {
            return Err(Error::UnsupportedEntryKind);
        };
        self.check_successor(*counter, *previous)?;
        let context = *approval.context();
        if *actor != context.recipient.device {
            return Err(Error::InvalidSigner);
        }
        self.check_pairing_view(&PairingView {
            scope: self.scope,
            context,
        })?;
        approval.verify(&self.scope)?;
        proof.verify(&self.scope, approval, operation)?;
        verify_signature(
            &context.recipient.signing_key,
            &entry.body().signing_bytes(&self.scope),
            entry.signature(),
        )?;
        Ok((*counter, context))
    }

    /// Check a new admission against transactional service facts, then advance
    /// only this in-memory projection. The service must resolve exact retries
    /// first and atomically consume the challenge, persist the entry and issue
    /// any grant and receipt. Resolve the session under the configured deployment.
    pub fn admit_recovery(
        &mut self,
        entry: &SignedEntry,
        context: RecoveryAdmissionContext,
    ) -> Result<(), Error> {
        self.check_recovery_context(entry, context)?;
        self.replay_recovery_admission(entry)
    }

    pub fn verify_recovery(
        &self,
        entry: &SignedEntry,
        context: RecoveryAdmissionContext,
    ) -> Result<(), Error> {
        self.check_recovery_context(entry, context)?;
        self.check_recovery_admission(entry).map(|_| ())
    }

    fn check_recovery_context(
        &self,
        entry: &SignedEntry,
        context: RecoveryAdmissionContext,
    ) -> Result<(), Error> {
        context.operation.require_unused()?;
        if context.caller.account != self.scope.account
            || context.caller.device != entry.body().actor
        {
            return Err(Error::InvalidSigner);
        }
        if !context.copy_current || context.cut_open || !context.candidate_eligible {
            return Err(Error::RecoveryUnavailable);
        }
        let Transition::RecoveryAdmission { challenge, .. } = &entry.body().transition else {
            return Err(Error::UnsupportedEntryKind);
        };
        if *challenge != context.stored_challenge {
            return Err(Error::RecoveryChallengeMismatch);
        }
        if context.now >= challenge.expires {
            return Err(Error::RecoveryChallengeExpired);
        }
        Ok(())
    }

    /// Replay a committed admission's signed evidence without testing expiry.
    pub fn replay_recovery_admission(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        let (counter, id, recipient) = self.check_recovery_admission(entry)?;
        self.recovery_challenges.insert(id);
        self.apply_admission(entry, counter, recipient);
        Ok(())
    }

    fn check_recovery_admission(
        &self,
        entry: &SignedEntry,
    ) -> Result<(NonZeroU64, Digest, DeviceRecord), Error> {
        let EntryBody {
            actor,
            operation,
            transition,
        } = entry.body();
        let Transition::RecoveryAdmission {
            counter,
            previous,
            challenge,
            proof,
            recipient,
        } = transition
        else {
            return Err(Error::InvalidPredecessor);
        };
        self.check_successor(*counter, *previous)?;
        if *actor != recipient.device {
            return Err(Error::InvalidSigner);
        }
        if self.recovery_challenges.contains(&challenge.id) {
            return Err(Error::DuplicateRecoveryChallenge);
        }
        challenge.verify_proof(self, recipient, operation, proof)?;
        verify_signature(
            &recipient.signing_key,
            &entry.body().signing_bytes(&self.scope),
            entry.signature(),
        )?;
        Ok((*counter, challenge.id, *recipient))
    }

    fn apply_admission(
        &mut self,
        entry: &SignedEntry,
        counter: NonZeroU64,
        recipient: DeviceRecord,
    ) {
        let insertion = self
            .roster
            .partition_point(|record| record.device.as_bytes() < recipient.device.as_bytes());
        self.roster.insert(insertion, recipient);
        self.counter = counter.get();
        self.tip = entry.hash(&self.scope);
    }

    /// Check signed-state eligibility only. The caller must check the session,
    /// current copy and cut status separately.
    pub fn check_recovery_candidate(&self, recipient: &DeviceRecord) -> Result<(), Error> {
        self.check_admission_candidate(recipient)
    }

    fn check_admission_candidate(&self, recipient: &DeviceRecord) -> Result<(), Error> {
        if self.head.is_none() {
            return Err(Error::InvalidPredecessor);
        }
        if self.roster.len() >= MAX_LOG_ROSTER {
            return Err(Error::LogCapacityExceeded);
        }
        if self.roster.iter().any(|member| {
            member.device == recipient.device
                || member.signing_key == recipient.signing_key
                || member.hpke_key == recipient.hpke_key
        }) {
            return Err(Error::InvalidSigner);
        }
        check_ed25519_key(recipient.signing_key)?;
        check_x25519_encoding(recipient.hpke_key)
    }

    /// Replay signed metadata without downloads; this cannot establish cutover or
    /// availability of the signed units. On error the projection is unchanged.
    pub fn replay_publication(&mut self, entry: &SignedEntry) -> Result<(), Error> {
        let (counter, head) = self.check_publication(entry)?;
        self.apply_publication(entry, counter, head);
        Ok(())
    }

    /// Validate a new publication against complete units from the supplied scoped
    /// lookup. The caller owns session, grant and cutover checks, durable operation
    /// status (including rejected IDs), and atomic persistence. Start from the
    /// committed log; replaying a signed entry alone does not establish commit.
    /// Units must come from the supplied scope and epoch; no AEAD is opened.
    /// The aggregate budget is checked before any lookup. The verifier drops
    /// each returned unit before requesting the next; the lookup can return
    /// an owned buffer without preloading the publication.
    /// An exact retry is resolved from its receipt, not by calling this method.
    pub fn admit_publication<B: AsRef<[u8]>>(
        &mut self,
        entry: &SignedEntry,
        caller: UuidV4,
        operation: OperationBinding,
        route: PublicationRoute,
        budget: PublicationByteBudget,
        find_unit: impl FnMut(&Scope, NonZeroU64, &UnitRef) -> Option<B>,
    ) -> Result<(), Error> {
        let (counter, head) =
            self.check_publication_admission(entry, caller, operation, route, budget, find_unit)?;
        self.apply_publication(entry, counter, head);
        Ok(())
    }

    /// Check a proposed publication without advancing the verified committed prefix.
    /// The caller must commit the same entry against the same predecessor.
    pub fn verify_publication<B: AsRef<[u8]>>(
        &self,
        entry: &SignedEntry,
        caller: UuidV4,
        operation: OperationBinding,
        route: PublicationRoute,
        budget: PublicationByteBudget,
        find_unit: impl FnMut(&Scope, NonZeroU64, &UnitRef) -> Option<B>,
    ) -> Result<(), Error> {
        self.check_publication_admission(entry, caller, operation, route, budget, find_unit)
            .map(|_| ())
    }

    fn check_publication_admission<'a, B: AsRef<[u8]>>(
        &self,
        entry: &'a SignedEntry,
        caller: UuidV4,
        operation: OperationBinding,
        route: PublicationRoute,
        budget: PublicationByteBudget,
        mut find_unit: impl FnMut(&Scope, NonZeroU64, &UnitRef) -> Option<B>,
    ) -> Result<(u64, &'a Head), Error> {
        operation.require_unused()?;
        if caller != entry.body().actor {
            return Err(Error::InvalidSigner);
        }
        let (counter, head) = self.check_publication(entry)?;
        let first_restart = if self.head.is_none() {
            self.restart
        } else {
            None
        };
        match (route, first_restart) {
            (PublicationRoute::Ordinary, None) => {}
            (PublicationRoute::RestartCutover(actual), Some(expected)) if actual == expected => {}
            _ => return Err(Error::RestartMismatch),
        }
        budget.check(head)?;
        let epoch = self.record.epoch;
        for (reference, manifest) in std::iter::once((head.manifest(), true))
            .chain(head.payload().iter().map(|reference| (reference, false)))
        {
            let bytes = find_unit(&self.scope, epoch, reference).ok_or(Error::MissingUnit)?;
            if bytes.as_ref().len() != reference.byte_length() {
                return Err(Error::InvalidLength);
            }
            let unit = ParsedUnit::parse(bytes.as_ref(), epoch, reference.id)?;
            unit.verify_reference(reference)?;
            let header = unit.header();
            let origin = self
                .payload_history
                .get(&reference.id)
                .map_or(head.revision(), |(_, origin)| *origin);
            if header.origin != origin || (header.position == UnitPosition::Manifest) != manifest {
                return Err(Error::HeaderMismatch);
            }
        }
        Ok((counter, head))
    }

    /// Signed binding and original revision of a manifest or payload, even after collection.
    pub fn retained_reference(&self, id: Id) -> Option<(UnitRef, Id, bool)> {
        self.manifests
            .get(&id)
            .map(|&(unit, origin)| (unit, origin, true))
            .or_else(|| {
                self.payload_history
                    .get(&id)
                    .map(|&(unit, origin)| (unit, origin, false))
            })
    }

    /// Returns where these exact ciphertext bytes first entered this verified log.
    pub fn payload_origin(&self, unit: &UnitRef) -> Option<Id> {
        self.payload_history
            .get(&unit.id)
            .and_then(|(known, origin)| (known == unit).then_some(*origin))
    }

    fn check_publication<'a>(&self, entry: &'a SignedEntry) -> Result<(u64, &'a Head), Error> {
        let EntryBody {
            actor,
            operation,
            transition,
        } = entry.body();
        let Transition::Publication {
            counter,
            previous,
            head,
        } = transition
        else {
            return Err(Error::InvalidPredecessor);
        };
        let signer = self.device(*actor).ok_or(Error::InvalidSigner)?;
        if self.publication_operations.contains(&(*actor, *operation)) {
            return Err(Error::DuplicateOperation);
        }
        self.check_successor(*counter, *previous)?;
        if self.revisions.contains(&head.revision()) {
            return Err(Error::DuplicateRevision);
        }
        let manifest_id = &head.manifest().id;
        if self.manifests.contains_key(manifest_id)
            || self.payload_history.contains_key(manifest_id)
            || head.payload().iter().any(|unit| {
                self.manifests.contains_key(&unit.id)
                    || self
                        .payload_history
                        .get(&unit.id)
                        .is_some_and(|(old, _)| old != unit)
            })
        {
            return Err(Error::InvalidHead);
        }
        verify_signature(
            &signer.signing_key,
            &entry.body().signing_bytes(&self.scope),
            entry.signature(),
        )?;
        if let Some(last) = self.head()
            && last.git_target().is_some() != head.git_target().is_some()
        {
            return Err(Error::InvalidHead);
        }
        if head.git_base() != self.head().and_then(Head::git_target) {
            return Err(Error::InvalidPredecessor);
        }
        Ok((counter.get(), head))
    }

    fn apply_publication(&mut self, entry: &SignedEntry, counter: u64, head: &Head) {
        self.publication_operations
            .insert((entry.body().actor, entry.body().operation));
        self.revisions.insert(head.revision());
        #[cfg(feature = "client")]
        if let Some(target) = head.git_target() {
            self.git_targets.push(target);
        }
        self.manifests
            .insert(head.manifest().id, (*head.manifest(), head.revision()));
        for unit in head.payload() {
            self.payload_history
                .entry(unit.id)
                .or_insert((*unit, head.revision()));
        }
        self.counter = counter;
        self.tip = entry.hash(&self.scope);
        #[cfg(feature = "client")]
        {
            self.parent_revision = self.head().map(Head::revision);
        }
        self.head = Some(head.clone());
    }
}

pub(crate) fn verify_signature(
    key: &PublicKey,
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), Error> {
    check_ed25519_key(*key)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .map_err(|_| Error::InvalidSignature)
}

pub(crate) fn check_ed25519_key(key: PublicKey) -> Result<(), Error> {
    CompressedEdwardsY(key)
        .decompress_rfc8032()
        .filter(|point| !point.is_small_order())
        .map(|_| ())
        .ok_or(Error::InvalidPublicKey)
}

pub(crate) fn check_x25519_encoding(key: PublicKey) -> Result<(), Error> {
    const OTHER_LOW_ORDER: [PublicKey; 2] = [
        decode_hex(b"e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800"),
        decode_hex(b"5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157"),
    ];
    const P: PublicKey = field_element(0xed);
    const MINUS_ONE: PublicKey = field_element(0xec);
    const ZERO: PublicKey = [0; 32];
    const ONE: PublicKey = {
        let mut bytes = ZERO;
        bytes[0] = 1;
        bytes
    };
    if key.iter().rev().cmp(P.iter().rev()).is_ge()
        || [ZERO, ONE, MINUS_ONE].contains(&key)
        || OTHER_LOW_ORDER.contains(&key)
    {
        return Err(Error::InvalidPublicKey);
    }
    Ok(())
}

const fn field_element(low_byte: u8) -> PublicKey {
    let mut bytes = [0xff; 32];
    bytes[0] = low_byte;
    bytes[31] = 0x7f;
    bytes
}

const fn decode_hex(hex: &[u8; 64]) -> PublicKey {
    const fn digit(x: u8) -> u8 {
        match x {
            b'0'..=b'9' => x - b'0',
            b'a'..=b'f' => x - b'a' + 10,
            _ => panic!("invalid hex literal"),
        }
    }
    let mut out = [0; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = digit(hex[2 * i]) * 16 + digit(hex[2 * i + 1]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8032_ed25519_verification_vector() {
        // RFC 8032 §7.1, test 1 (empty message).
        let public =
            decode_hex(b"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(&decode_hex(
            b"e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155",
        ));
        signature[32..].copy_from_slice(&decode_hex(
            b"5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ));
        assert_eq!(verify_signature(&public, b"", &signature), Ok(()));
        assert_eq!(
            verify_signature(&public, b"x", &signature),
            Err(Error::InvalidSignature)
        );
        signature[63] |= 0x80;
        assert_eq!(
            verify_signature(&public, b"", &signature),
            Err(Error::InvalidSignature)
        );
    }

    #[test]
    fn signing_keys_must_be_on_curve_and_canonically_encoded() {
        let mut off_curve = [0; 32];
        off_curve[0] = 2;
        let noncanonical = field_element(0xf0); // p + 3
        for key in [off_curve, noncanonical] {
            assert_eq!(
                verify_signature(&key, b"", &[0; 64]),
                Err(Error::InvalidPublicKey)
            );
        }
    }

    #[test]
    fn identity_signing_key_cannot_authorize_an_entry() {
        let mut identity = [0; 32];
        identity[0] = 1;
        // R=B, S=1 satisfies the verification equation for the identity A.
        let mut signature = [0x66; 64];
        signature[0] = 0x58;
        signature[32..].fill(0);
        signature[32] = 1;
        assert_eq!(
            verify_signature(&identity, b"any message", &signature),
            Err(Error::InvalidPublicKey)
        );
    }
}
