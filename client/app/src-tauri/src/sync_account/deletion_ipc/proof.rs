use std::path::Path;

use sha2::{Digest, Sha256};
use situate_sync_protocol::AccountScope;

use crate::sync_account::{Reason, client::Vault, portable::private_data_root};

const CONFIRMED: [u8; 32] = [1; 32];

fn key(data: &Path, scope: AccountScope) -> Result<String, Reason> {
    let data = private_data_root(data).map_err(|_| Reason::Storage)?;
    let digest = Sha256::new()
        .chain_update(crate::sync_account::CREDENTIAL_SCOPE)
        .chain_update(scope.service)
        .chain_update(scope.account.as_bytes())
        .chain_update(crate::sync_account::credential_directory(&data))
        .finalize();
    Ok(format!("account-deletion-confirmed-v1:{digest:x}"))
}

/// Record only the successful confirmation response to this device's own deletion request.
pub(super) fn record(vault: &dyn Vault, data: &Path, scope: AccountScope) -> Result<(), Reason> {
    vault.write(&key(data, scope)?, &CONFIRMED)
}

pub(in crate::sync_account) fn confirmed(
    vault: &dyn Vault,
    data: &Path,
    scope: AccountScope,
) -> bool {
    key(data, scope)
        .and_then(|key| vault.read(&key))
        .is_ok_and(|value| value == Some(CONFIRMED))
}
