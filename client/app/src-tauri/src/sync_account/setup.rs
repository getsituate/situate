use std::num::NonZeroU64;

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use situate_sync_protocol::{
    EntryBody, Error, GenesisAttachment, GenesisSubmission, Id, LocalRecoveryRecipient,
    RecoveryEnvelope, RecoveryKey, RestartBinding, Scope, SignedEntry, Transition, UuidV4,
    create_recovery,
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) mod binding;
pub(crate) mod creator;
#[cfg(any(target_vendor = "apple", windows))]
mod cursor;
#[cfg(any(target_vendor = "apple", windows))]
#[allow(
    dead_code,
    reason = "Some reconciliation details are not yet exposed by the workspace interface."
)]
pub(crate) mod exchange;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) mod product;
#[cfg(any(target_vendor = "apple", windows))]
mod receive;

#[cfg(all(feature = "native-smoke", target_os = "ios"))]
pub(crate) fn check_ios_storage(
    data: &std::path::Path,
    location: &situate_core::workspaces::Location,
    root: &std::path::Path,
) -> std::io::Result<()> {
    use binding::{BindingStore, Source};

    if location.sync_root()? != root
        || situate_core::workspaces::sync_destination(root)
            .map_err(std::io::Error::other)?
            .id
            != location.id
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let staging = super::portable::staging_dir(data, "smoke-")?;
    let records = super::upload::WorkspaceRecords::capture(root, &location.id, staging.path())
        .map_err(|_| std::io::Error::other("Cannot capture the open workspace"))?;
    // The smoke app has a development version. Exercise the sandbox with a compatible reader.
    let reader = situate_migrations::MIGRATIONS
        .iter()
        .rev()
        .find_map(|migration| migration.minimum_app_version)
        .ok_or(std::io::ErrorKind::InvalidData)?;
    situate_core::sync_portable_inventory::stage_header(&records.header, staging.path(), reader)?;
    situate_core::sync_portable_inventory::NewWorkspaceFolder::select(
        root.parent().ok_or(std::io::ErrorKind::InvalidInput)?,
        "Restored",
    )?;
    let store = BindingStore::new(staging.path(), &location.id, Source::read(root)?, [1; 32])?;
    if store.load()?.is_some() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    staging.close()
}

pub(crate) struct SetupDraft {
    recovery: RecoveryKey,
    setup: ConfirmedSetup,
}

/// The renderer may display the exported text while this attempt is open. The
/// native handle cannot export it again or produce a submission before confirmation.
pub(crate) struct ShownSetup(ConfirmedSetup);

pub(crate) struct ConfirmedSetup {
    binding: Uuid,
    scope: Scope,
    device: UuidV4,
    signing_seed: Zeroizing<[u8; 32]>,
    hpke_secret: Zeroizing<[u8; 32]>,
    content_key: Zeroizing<[u8; 32]>,
    genesis: SignedEntry,
    envelope: RecoveryEnvelope,
}

impl SetupDraft {
    /// Call for the explicitly selected reservation and registered device.
    /// Preparation starts no transport and persists no plaintext.
    fn new(binding: Uuid, scope: Scope, device: UuidV4, operation: Id) -> Result<Self, Error> {
        let random = SystemRandom::new();
        let signing_seed = random_key(&random)?;
        let hpke_secret = random_key(&random)?;
        let signing = Ed25519KeyPair::from_seed_unchecked(&*signing_seed)
            .map_err(|_| Error::InvalidPublicKey)?;
        let (recovery, material) =
            create_genesis(scope, device, operation, &signing, &hpke_secret, None)?;
        Ok(Self {
            recovery,
            setup: ConfirmedSetup {
                binding,
                scope,
                device,
                signing_seed,
                hpke_secret,
                content_key: material.content_key,
                genesis: material.genesis,
                envelope: material.envelope,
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
    #[cfg(test)]
    pub(in crate::sync_account) fn test_packet(&self) -> Vec<u8> {
        situate_sync_protocol::GenesisRequest::Submit(Box::new(self.genesis_submission().unwrap()))
            .encode()
    }

    fn genesis_submission(&self) -> Result<GenesisSubmission<'_>, Error> {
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

struct GenesisMaterial {
    content_key: Zeroizing<[u8; 32]>,
    genesis: SignedEntry,
    envelope: RecoveryEnvelope,
}

fn create_genesis(
    scope: Scope,
    device: UuidV4,
    operation: Id,
    signing: &Ed25519KeyPair,
    hpke: &[u8; 32],
    restart: Option<RestartBinding>,
) -> Result<(RecoveryKey, GenesisMaterial), Error> {
    let content_key = random_key(&SystemRandom::new())?;
    let creator = LocalRecoveryRecipient::from_local_keys(device, signing, hpke)?.record();
    let (recovery, envelope) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &content_key,
        &creator.signing_key,
    )?;
    let genesis = EntryBody {
        actor: device,
        operation,
        transition: Transition::Genesis {
            creator,
            record_hash: envelope.record.hash(&scope),
            restart,
        },
    }
    .sign(&scope, signing)?;
    Ok((
        recovery,
        GenesisMaterial {
            content_key,
            genesis,
            envelope,
        },
    ))
}

fn random_key(random: &SystemRandom) -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut secret = Zeroizing::new([0; 32]);
    random.fill(&mut *secret).map_err(|_| Error::Randomness)?;
    Ok(secret)
}

#[cfg(test)]
mod tests;
