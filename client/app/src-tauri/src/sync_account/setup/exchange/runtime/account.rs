use std::path::Path;

use sha2::{Digest, Sha256};
use situate_sync_protocol::{Scope, UuidV4};
use tauri::{AppHandle, Manager, Runtime};

use crate::{
    device_secret::Store,
    sync_account::{Failure, Reason, Service, client::Vault, portable::private_data_root},
};

const LOCATORS: Store = Store::new(
    "dev.situate.sync-account-locator.local.v1",
    "Situate synchronization account selection",
);

fn key(data: &Path, scope: Scope, device: UuidV4) -> String {
    let digest = Sha256::new()
        .chain_update(crate::sync_account::CREDENTIAL_SCOPE)
        .chain_update(scope.service)
        .chain_update(scope.account.as_bytes())
        .chain_update(device.as_bytes())
        .chain_update(crate::sync_account::credential_directory(data))
        .finalize();
    format!("{digest:x}")
}

/// The caller must have selected this owner using the given saved sign-in.
pub(crate) fn remember_account<R: Runtime>(
    app: &AppHandle<R>,
    data: &Path,
    email: &str,
    scope: Scope,
    device: UuidV4,
) -> Result<(), Failure> {
    let service = app.try_state::<Service>().ok_or(Reason::Unavailable)?;
    let client = service.client.as_deref().ok_or(Reason::Unavailable)?;
    if !client.http.is_https() || client.http.service_namespace() != scope.service {
        return Err(Reason::InvalidInput.into());
    }
    let locator = client.linked_locator(email)?;
    let data = private_data_root(data).map_err(|_| Reason::Storage)?;
    write(&LOCATORS, &data, scope, device, locator).map_err(Into::into)
}

fn write(
    vault: &dyn Vault,
    data: &Path,
    scope: Scope,
    device: UuidV4,
    locator: [u8; 32],
) -> Result<(), Reason> {
    let address = key(data, scope, device);
    if vault.read(&address)? != Some(locator) {
        vault.write(&address, &locator)?;
    }
    Ok(())
}

pub(in crate::sync_account) fn read(
    data: &Path,
    scope: Scope,
    device: UuidV4,
) -> Result<Option<[u8; 32]>, Reason> {
    LOCATORS.read(&key(data, scope, device))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locator_addresses_separate_app_data_service_account_and_device_but_not_copy() {
        let data = Path::new("/fixture/profile");
        let id = || UuidV4::from_bytes(*uuid::Uuid::new_v4().as_bytes()).unwrap();
        let scope = Scope {
            service: [2; 32],
            account: id(),
            copy: id(),
        };
        let device = id();
        assert_eq!(
            key(data, scope, device),
            key(
                data,
                Scope {
                    copy: id(),
                    ..scope
                },
                device
            )
        );
        assert_ne!(
            key(data, scope, device),
            key(
                data,
                Scope {
                    service: [3; 32],
                    ..scope
                },
                device
            )
        );
        assert_ne!(
            key(data, scope, device),
            key(
                data,
                Scope {
                    account: id(),
                    ..scope
                },
                device
            )
        );
        assert_ne!(key(data, scope, device), key(data, scope, id()));
        assert_ne!(
            key(data, scope, device),
            key(Path::new("/fixture/other-profile"), scope, device)
        );
    }
}
