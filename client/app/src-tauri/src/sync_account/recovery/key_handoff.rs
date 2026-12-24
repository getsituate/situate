use std::io;

use sha2::{Digest, Sha256};
use situate_core::{
    sync_mutation_journal::{MutationJournal, PendingMutation, Resolution},
    sync_pin::{KeyRef, Pin, PinStore},
};
use uuid::Builder;
use zeroize::Zeroizing;

use crate::device_secret::Store;

use super::super::client::Vault;

pub(in crate::sync_account) const KEY_VAULT: Store = Store::new(
    "dev.situate.sync-content-key.local.v1",
    "Situate workspace synchronization key",
);

pub(in crate::sync_account) struct SecuredPin {
    expected: Pin,
    ready: Pin,
}

pub(in crate::sync_account) fn secure(
    vault: &dyn Vault,
    operation: [u8; 32],
    checkpoint: Pin,
    key: &[u8; 32],
) -> io::Result<SecuredPin> {
    let pinned = checkpoint.key_ref;
    // Reopening the same pending operation must find a write whose result was lost,
    // without putting the key or a second durable intent on disk.
    let key_ref = pinned.unwrap_or_else(|| operation_key_ref(&checkpoint, operation));
    let name = address(&checkpoint, key_ref);
    match read(vault, &name)? {
        Some(stored) => check_key(&stored, key)?,
        None if pinned.is_none() => {
            vault.write(&name, key).map_err(|_| vault_error())?;
            let stored = read(vault, &name)?.ok_or_else(vault_error)?;
            check_key(&stored, key)?;
        }
        None => return Err(vault_error()),
    }

    Ok(SecuredPin {
        expected: checkpoint,
        ready: Pin {
            key_ref: Some(key_ref),
            ..checkpoint
        },
    })
}

impl SecuredPin {
    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) fn initialize(self, pins: &PinStore) -> io::Result<Pin> {
        pins.initialize_new(&self.ready)?;
        Ok(self.ready)
    }

    pub(in crate::sync_account) fn commit(
        self,
        journal: &MutationJournal,
        pending: &PendingMutation,
        pins: &PinStore,
    ) -> io::Result<()> {
        pins.compare_and_replace(&self.expected, &self.ready)?;
        journal.resolve(pending, Resolution::VerifiedAndPinnedCommit)
    }
}

fn context(domain: &[u8], pin: &Pin) -> Sha256 {
    Sha256::new()
        .chain_update(domain)
        .chain_update(pin.scope.binding.as_bytes())
        .chain_update(pin.scope.service)
        .chain_update(pin.scope.account.as_bytes())
        .chain_update(pin.scope.copy.as_bytes())
        .chain_update(pin.scope.device.as_bytes())
        .chain_update(pin.epoch.get().to_be_bytes())
}

fn operation_key_ref(pin: &Pin, operation: [u8; 32]) -> KeyRef {
    let digest = context(b"situate-recovery-key-reference-v1", pin)
        .chain_update(operation)
        .finalize();
    let bytes = digest[..16].try_into().expect("SHA-256 prefix");
    KeyRef::new(Builder::from_random_bytes(bytes).into_uuid()).expect("RFC 4122 UUIDv4")
}

pub(in crate::sync_account) fn address(pin: &Pin, key_ref: KeyRef) -> String {
    let digest = context(b"situate-content-key-vault-address-v1", pin)
        .chain_update(key_ref.id().as_bytes())
        .finalize();
    format!("{digest:x}")
}

pub(in crate::sync_account) fn load_pinned(
    vault: &dyn Vault,
    pin: &Pin,
) -> io::Result<Zeroizing<[u8; 32]>> {
    let key_ref = pin.key_ref.ok_or(io::ErrorKind::NotFound)?;
    read(vault, &address(pin, key_ref))?.ok_or_else(|| io::ErrorKind::NotFound.into())
}

fn read(vault: &dyn Vault, name: &str) -> io::Result<Option<Zeroizing<[u8; 32]>>> {
    vault
        .read(name)
        .map(|key| key.map(Zeroizing::new))
        .map_err(|_| vault_error())
}

fn check_key(stored: &[u8; 32], expected: &[u8; 32]) -> io::Result<()> {
    if stored != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Workspace key does not match",
        ));
    }
    Ok(())
}

fn vault_error() -> io::Error {
    io::Error::other("Workspace key storage is unavailable")
}

#[cfg(test)]
mod tests;
