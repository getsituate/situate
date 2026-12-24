use situate_core::sync_reconciliation::OwnerStates;

use super::cursor::{Integrated, LocalResolution, ResolutionKind};

pub(super) fn only_plugins_differ(local: OwnerStates, incoming: Integrated) -> bool {
    local.plugins != incoming.domains.plugins
        && OwnerStates {
            plugins: local.plugins,
            reads: local.reads,
            ..incoming.domains
        } == local
}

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
