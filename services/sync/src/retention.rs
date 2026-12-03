use std::time::Duration;

use situate_sync::Store;

pub(crate) const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) fn sweep(store: &mut Store) {
    if let Err(error) = store.expire_v1_deletion_verifications() {
        eprintln!("situate-sync: cannot clean up expired deletion verifications: {error}");
    }
    if let Err(error) = store.expire_staged_batch() {
        eprintln!("situate-sync: cannot clean up expired uploads: {error}");
    }
    if let Err(error) = store.expire_pairing_batch() {
        eprintln!("situate-sync: cannot clean up expired pairing attempts: {error}");
    }
}
