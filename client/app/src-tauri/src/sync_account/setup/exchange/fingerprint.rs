use sha2::{Digest as _, Sha256};
use situate_core::{sync_git_snapshot::GitHistoryRoots, sync_reconciliation::OwnerStates};
use situate_sync_protocol::Digest;

use crate::sync_account::upload::OpenWorkspaceCapture;

pub(super) fn capture(capture: &OpenWorkspaceCapture) -> OwnerStates {
    with_roots(capture, capture.git.roots())
}

pub(super) fn with_roots(capture: &OpenWorkspaceCapture, roots: &GitHistoryRoots) -> OwnerStates {
    records(&capture.records, roots)
}

pub(in crate::sync_account) fn records(
    records: &crate::sync_account::upload::WorkspaceRecords,
    roots: &GitHistoryRoots,
) -> OwnerStates {
    let [_, conversations, plugins, drafts] = records.digests();
    let (header, reads) = situate_core::sync_portable_inventory::header_digests(&records.header);
    OwnerStates {
        files: file_history(roots),
        header,
        reads,
        conversations,
        plugins,
        drafts,
    }
}

pub(super) fn file_history(roots: &GitHistoryRoots) -> Digest {
    history(
        roots.active.as_bytes(),
        roots
            .retained
            .iter()
            .map(|(name, oid)| (name.as_slice(), oid.as_bytes())),
    )
}

// Pack encoding and chunk boundaries do not change the Git history it represents.
fn history<'a>(
    active: &[u8],
    retained: impl ExactSizeIterator<Item = (&'a [u8], &'a [u8])>,
) -> Digest {
    let mut hash = Sha256::new()
        .chain_update(b"situate-file-roots-v1")
        .chain_update(active);
    hash.update((retained.len() as u64).to_be_bytes());
    for (name, oid) in retained {
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name);
        hash.update(oid);
    }
    hash.finalize().into()
}
