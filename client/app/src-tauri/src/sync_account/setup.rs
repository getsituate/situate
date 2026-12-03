use std::num::NonZeroU64;

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use situate_sync_protocol::{
    EntryBody, Error, GenesisAttachment, GenesisSubmission, Id, LocalRecoveryRecipient,
    RecoveryEnvelope, RecoveryKey, Scope, SignedEntry, Transition, UuidV4, create_recovery,
};
use zeroize::Zeroizing;

pub(crate) struct SetupDraft {
    recovery: RecoveryKey,
    setup: ConfirmedSetup,
}

/// The renderer may display the exported text while this attempt is open. The
/// native handle cannot export it again or produce a submission before confirmation.
pub(crate) struct ShownSetup(ConfirmedSetup);

pub(crate) struct ConfirmedSetup {
    pub(crate) scope: Scope,
    pub(crate) device: UuidV4,
    pub(crate) signing_seed: Zeroizing<[u8; 32]>,
    pub(crate) hpke_secret: Zeroizing<[u8; 32]>,
    pub(crate) content_key: Zeroizing<[u8; 32]>,
    genesis: SignedEntry,
    envelope: RecoveryEnvelope,
}

impl SetupDraft {
    /// Call for the explicitly selected reservation and registered device.
    /// Preparation starts no transport and persists no plaintext.
    pub(crate) fn new(scope: Scope, device: UuidV4, operation: Id) -> Result<Self, Error> {
        let random = SystemRandom::new();
        let signing_seed = random_key(&random)?;
        let hpke_secret = random_key(&random)?;
        let content_key = random_key(&random)?;
        let signing = Ed25519KeyPair::from_seed_unchecked(&*signing_seed)
            .map_err(|_| Error::InvalidPublicKey)?;
        let creator =
            LocalRecoveryRecipient::from_local_keys(device, &signing, &hpke_secret)?.record();
        let genesis_key = signing
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| Error::InvalidPublicKey)?;
        let (recovery, envelope) = create_recovery(
            &scope,
            NonZeroU64::MIN,
            NonZeroU64::MIN,
            &content_key,
            &genesis_key,
        )?;
        let genesis = EntryBody {
            actor: device,
            operation,
            transition: Transition::Genesis {
                creator,
                record_hash: envelope.record.hash(&scope),
                restart: None,
            },
        }
        .sign(&scope, &signing)?;
        Ok(Self {
            recovery,
            setup: ConfirmedSetup {
                scope,
                device,
                signing_seed,
                hpke_secret,
                content_key,
                genesis,
                envelope,
            },
        })
    }

    pub(crate) fn show(self) -> (ShownSetup, Zeroizing<String>) {
        (ShownSetup(self.setup), self.recovery.for_export())
    }
}

impl ShownSetup {
    /// Consume the open attempt only after the user confirms that they saved the key.
    pub(crate) fn confirm_saved(self) -> ConfirmedSetup {
        self.0
    }
}

impl ConfirmedSetup {
    /// The caller must securely save the local keys and journal the exact signed
    /// submission under the same authenticated session before dispatch.
    pub(crate) fn genesis_submission(&self) -> Result<GenesisSubmission<'_>, Error> {
        GenesisSubmission::new(
            self.scope,
            self.genesis.clone(),
            GenesisAttachment {
                record: self.envelope.record,
                ciphertext: &self.envelope.ciphertext,
            },
        )
    }
}

fn random_key(random: &SystemRandom) -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut secret = Zeroizing::new([0; 32]);
    random.fill(&mut *secret).map_err(|_| Error::Randomness)?;
    Ok(secret)
}

#[cfg(test)]
mod tests;
