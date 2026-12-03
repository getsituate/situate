use sha2::{Digest as _, Sha256};
use situate_core::sync_git_snapshot::GitHistoryRoots;
use situate_sync_protocol::{Digest, manifest::Manifest};

use crate::sync_account::upload::OpenWorkspaceCapture;

// Pack encoding and chunk boundaries are not portable domain changes.
pub(super) fn capture(capture: &OpenWorkspaceCapture) -> Digest {
    with_roots(capture, capture.git.roots())
}

pub(super) fn with_roots(capture: &OpenWorkspaceCapture, roots: &GitHistoryRoots) -> Digest {
    fingerprint(
        roots.active.as_bytes(),
        roots
            .retained
            .iter()
            .map(|(name, oid)| (name.as_slice(), oid.as_bytes())),
        capture
            .records
            .exports()
            .into_iter()
            .map(|bytes| Sha256::digest(bytes).into()),
    )
}

pub(super) fn same_history(capture: &OpenWorkspaceCapture, manifest: &Manifest) -> bool {
    let roots = capture.git.roots();
    roots.active.as_bytes() == manifest.active
        && roots.retained.len() == manifest.retained.len()
        && roots
            .retained
            .iter()
            .zip(&manifest.retained)
            .all(|((name, oid), root)| *name == root.name && oid.as_bytes() == root.commit)
}

pub(super) fn manifest(manifest: &Manifest) -> Digest {
    fingerprint(
        &manifest.active,
        manifest
            .retained
            .iter()
            .map(|root| (root.name.as_slice(), root.commit.as_slice())),
        manifest.exports.iter().map(|export| export.payload.digest),
    )
}

fn fingerprint<'a>(
    active: &[u8],
    retained: impl ExactSizeIterator<Item = (&'a [u8], &'a [u8])>,
    exports: impl Iterator<Item = Digest>,
) -> Digest {
    let mut hash = Sha256::new()
        .chain_update(b"situate-portable-domains-v1")
        .chain_update(active);
    hash.update((retained.len() as u64).to_be_bytes());
    for (name, oid) in retained {
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name);
        hash.update(oid);
    }
    for export in exports {
        hash.update(export);
    }
    hash.finalize().into()
}
