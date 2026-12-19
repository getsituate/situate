use std::io;

use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use sha2::{Digest, Sha256};
use situate_sync_protocol::{Scope, UuidV4};
use uuid::{Builder, Uuid};
use zeroize::Zeroizing;

use super::client::Vault;
use crate::device_secret::Store;

pub(super) const VAULT: Store = Store::new(
    "dev.situate.sync-recipient.local.v1",
    "Situate synchronization device key",
);

pub(super) fn receive_binding(scope: Scope, device: UuidV4) -> Uuid {
    let hash = scope_hash(b"situate-received-copy-binding-v1", scope, device);
    Builder::from_random_bytes(hash[..16].try_into().expect("SHA-256 prefix")).into_uuid()
}

fn scope_hash(label: &[u8], scope: Scope, device: UuidV4) -> sha2::digest::Output<Sha256> {
    Sha256::new()
        .chain_update(label)
        .chain_update(scope.service)
        .chain_update(scope.account.as_bytes())
        .chain_update(scope.copy.as_bytes())
        .chain_update(device.as_bytes())
        .finalize()
}

pub(super) struct RecipientKeys {
    pub signing: Ed25519KeyPair,
    pub hpke: Zeroizing<[u8; 32]>,
}

// The caller holds the selected account's native lock through provisioning.
impl RecipientKeys {
    pub(super) fn load(
        vault: &dyn Vault,
        scope: Scope,
        device: UuidV4,
        allow_create: bool,
    ) -> io::Result<Self> {
        let address = scope_hash(b"situate-recipient-device-v1", scope, device);
        let address = format!("{address:x}");
        let read = || {
            vault
                .read(&address)
                .map(|key| key.map(Zeroizing::new))
                .map_err(unavailable)
        };
        let seed = match read()? {
            Some(seed) => seed,
            None if allow_create => {
                let mut seed = Zeroizing::new([0; 32]);
                SystemRandom::new()
                    .fill(seed.as_mut())
                    .map_err(unavailable)?;
                vault.write(&address, &seed).map_err(unavailable)?;
                if read()?.as_deref() != Some(&*seed) {
                    return Err(unavailable(()));
                }
                seed
            }
            None => return Err(unavailable(())),
        };
        let derive = |label| {
            let mut output = Zeroizing::new([0; 32]);
            output.copy_from_slice(
                hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, seed.as_ref()), label).as_ref(),
            );
            output
        };
        Ok(Self {
            signing: Ed25519KeyPair::from_seed_unchecked(derive(b"signing").as_ref())
                .map_err(unavailable)?,
            hpke: derive(b"hpke"),
        })
    }
}

fn unavailable(_: impl Sized) -> io::Error {
    io::Error::other("Synchronization device keys unavailable")
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Mutex};

    use super::*;
    use crate::sync_account::Reason;
    use ring::signature::KeyPair;

    #[derive(Default)]
    struct MemoryVault(Mutex<HashMap<String, [u8; 32]>>);

    impl Vault for MemoryVault {
        fn read(&self, key: &str) -> Result<Option<[u8; 32]>, Reason> {
            Ok(self.0.lock().unwrap().get(key).copied())
        }
        fn write(&self, key: &str, secret: &[u8; 32]) -> Result<(), Reason> {
            assert!(self.0.lock().unwrap().insert(key.into(), *secret).is_none());
            Ok(())
        }
        fn remove(&self, key: &str) -> Result<(), Reason> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn recipient_keys_reopen_only_in_their_exact_scope() {
        let id = || UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
        let scope = Scope {
            service: [2; 32],
            account: id(),
            copy: id(),
        };
        let device = id();
        let vault = MemoryVault::default();
        assert!(RecipientKeys::load(&vault, scope, device, false).is_err());
        let first = RecipientKeys::load(&vault, scope, device, true).unwrap();
        let reopened = RecipientKeys::load(&vault, scope, device, false).unwrap();
        assert_eq!(
            first.signing.public_key().as_ref(),
            reopened.signing.public_key().as_ref()
        );
        assert_eq!(*first.hpke, *reopened.hpke);
        for (different, other_device) in [
            (
                Scope {
                    service: [3; 32],
                    ..scope
                },
                device,
            ),
            (
                Scope {
                    account: id(),
                    ..scope
                },
                device,
            ),
            (
                Scope {
                    copy: id(),
                    ..scope
                },
                device,
            ),
            (scope, id()),
        ] {
            assert!(RecipientKeys::load(&vault, different, other_device, false).is_err());
            assert_ne!(
                receive_binding(scope, device),
                receive_binding(different, other_device)
            );
        }
        assert_eq!(vault.0.lock().unwrap().len(), 1);
    }
}
