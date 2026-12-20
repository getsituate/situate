use std::num::NonZeroU64;

use ring::{
    rand,
    rand::SecureRandom as _,
    signature::{Ed25519KeyPair, KeyPair as _},
};
use zeroize::Zeroizing;

use crate::{
    EntryBody, Error, MAX_LOG_COUNTER, RecoveryAttachment, RecoveryReplacementRequest, Scope,
    Transition, UnitHeader, UnitPosition, UuidV4, VerifiedLog, open,
};

use super::{RecoveryEnvelope, RecoveryKey, create_recovery, open_recovery};

#[must_use]
pub struct PendingRecoveryReplacement {
    scope: Scope,
    body: EntryBody,
    key: RecoveryKey,
    envelope: RecoveryEnvelope,
}

impl PendingRecoveryReplacement {
    /// Use the log verified against the device's saved checkpoint and the ciphertext
    /// of its signed head. No signing or network request takes place here.
    pub fn prepare(
        log: &VerifiedLog,
        actor: UuidV4,
        content_key: &[u8; 32],
        manifest_ciphertext: &[u8],
    ) -> Result<Self, Error> {
        if log.device(actor).is_none() {
            return Err(Error::InvalidSigner);
        }
        let head = log.head().ok_or(Error::InvalidPredecessor)?;
        let (counter, previous) = log.tip();
        let counter = next(counter)
            .filter(|n| n.get() <= MAX_LOG_COUNTER)
            .ok_or(Error::LogCapacityExceeded)?;
        let generation = next(log.record().generation.get()).ok_or(Error::InvalidRecord)?;
        let scope = *log.scope();
        let epoch = log.record().epoch;
        drop(Zeroizing::new(open(
            &scope,
            content_key,
            &UnitHeader {
                epoch,
                origin: head.revision(),
                id: head.manifest().id,
                position: UnitPosition::Manifest,
            },
            head.manifest(),
            manifest_ciphertext,
        )?));
        let genesis = log.creator().signing_key;
        let (key, envelope) = create_recovery(&scope, epoch, generation, content_key, &genesis)?;
        let opened = open_recovery(
            &scope,
            &key,
            RecoveryAttachment {
                record: envelope.record,
                ciphertext: &envelope.ciphertext,
            },
        )?;
        if &*opened.content_key != content_key || opened.genesis_signing_key != genesis {
            return Err(Error::InvalidRecord);
        }
        let mut operation = [0; 32];
        rand::SystemRandom::new()
            .fill(&mut operation)
            .map_err(|_| Error::Randomness)?;
        Ok(Self {
            scope,
            body: EntryBody {
                actor,
                operation,
                transition: Transition::RecoveryReplacement {
                    counter,
                    previous,
                    record_hash: envelope.record.hash(&scope),
                },
            },
            key,
            envelope,
        })
    }

    pub fn with_key_for_display(&self, show: impl FnOnce(&str)) {
        show(&self.key.for_export());
    }

    /// Call only after explicit confirmation that the displayed key was saved.
    /// Journal and retry the exact sealed request; this consumes the display flow.
    pub fn confirm_saved(
        self,
        log: &VerifiedLog,
        signing: &Ed25519KeyPair,
    ) -> Result<RecoveryReplacementRequest, Error> {
        if *log.scope() != self.scope || self.body.previous() != Some(log.tip().1) {
            return Err(Error::InvalidPredecessor);
        }
        let device = log.device(self.body.actor).ok_or(Error::InvalidSigner)?;
        if signing.public_key().as_ref() != device.signing_key {
            return Err(Error::InvalidSigner);
        }
        RecoveryReplacementRequest::submit(
            self.scope,
            self.body.sign(&self.scope, signing)?,
            RecoveryAttachment {
                record: self.envelope.record,
                ciphertext: &self.envelope.ciphertext,
            },
        )
    }
}

fn next(value: u64) -> Option<NonZeroU64> {
    value.checked_add(1).and_then(NonZeroU64::new)
}
