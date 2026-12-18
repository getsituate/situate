use std::io;

use sha2::{Digest as _, Sha256};
use situate_core::{sync_git_snapshot::GitHistoryRoots, sync_reconciliation::OwnerStates};
use situate_sync_protocol::{Digest, manifest::Manifest};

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

pub(in crate::sync_account) fn manifest(manifest: &Manifest) -> io::Result<OwnerStates> {
    let [header, conversations, plugins, drafts] = manifest.exports.as_slice() else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    Ok(OwnerStates {
        files: history(
            &manifest.active,
            manifest
                .retained
                .iter()
                .map(|root| (root.name.as_slice(), root.commit.as_slice())),
        ),
        header: header.payload.digest,
        reads: None,
        conversations: conversations.payload.digest,
        plugins: plugins.payload.digest,
        drafts: drafts.payload.digest,
    })
}

use super::cursor::{Integrated, LocalResolution, ResolutionKind};

pub(super) fn receive_steps(
    mut base: OwnerStates,
    local: OwnerStates,
    incoming: Integrated,
    merged: OwnerStates,
) -> impl Iterator<Item = LocalResolution> {
    macro_rules! acknowledge_equal {
        ($field:ident) => {
            if local.$field == incoming.domains.$field {
                base.$field = local.$field;
            }
        };
    }
    acknowledge_equal!(files);
    acknowledge_equal!(conversations);
    acknowledge_equal!(header);
    acknowledge_equal!(plugins);
    acknowledge_equal!(drafts);

    macro_rules! step {
        ($field:ident, $kind:ident) => {{
            let after = OwnerStates {
                $field: merged.$field,
                ..local
            };
            (after != local).then_some(LocalResolution {
                predecessor: incoming,
                before: local,
                after,
                kind: ResolutionKind::$kind,
                partial_base: (after != merged).then_some(OwnerStates {
                    $field: merged.$field,
                    ..base
                }),
            })
        }};
    }
    [
        step!(conversations, ConversationAddition),
        step!(header, Settings),
        step!(plugins, PluginAddition),
        step!(drafts, DraftRecovery),
        step!(files, FileFastForward),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn settings_step(mut intent: LocalResolution, postimage: &[u8]) -> LocalResolution {
    let (header, _) = situate_core::sync_portable_inventory::header_digests(postimage);
    if intent.after.header != header {
        intent.after.header = header;
        intent.partial_base = Some(OwnerStates {
            header,
            ..intent.partial_base.unwrap_or(intent.predecessor.domains)
        });
    }
    intent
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
