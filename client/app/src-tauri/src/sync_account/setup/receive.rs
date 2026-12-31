use situate_core::sync_reconciliation::OwnerStates;

use super::cursor::{Integrated, LocalResolution, ResolutionKind};

pub(super) fn receive_steps(
    mut base: OwnerStates,
    local: OwnerStates,
    incoming: Integrated,
    combined: OwnerStates,
) -> impl Iterator<Item = LocalResolution> {
    let merged = base.reconcile(local, combined);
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
        ($field:ident, $kind:ident, $eligible:expr) => {{
            let after = OwnerStates {
                $field: combined.$field,
                ..local
            };
            (after != local && $eligible).then_some(LocalResolution {
                predecessor: incoming,
                before: local,
                after,
                kind: ResolutionKind::$kind,
                received_chat: None,
                chat_receipt: None,
                partial_base: (Some(after) != merged).then_some(OwnerStates {
                    $field: combined.$field,
                    ..base
                }),
            })
        }};
    }
    [
        step!(
            conversations,
            ConversationAddition,
            local.conversations == base.conversations
        ),
        step!(header, Settings, local.header == base.header),
        step!(plugins, PluginAddition, combined.plugins != base.plugins),
        step!(drafts, DraftRecovery, local.drafts == base.drafts),
        step!(files, FileFastForward, local.files == base.files),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn plugin_step(
    mut intent: LocalResolution,
    base: OwnerStates,
    plan: &situate_core::sync_portable_plugins::PluginStep<'_>,
) -> LocalResolution {
    use sha2::{Digest, Sha256};
    intent.after.plugins = Sha256::digest(&plan.postimage).into();
    if !plan.complete {
        // Keep a verified publication as the three-way base until every
        // package is accounted for, even if an intermediate result is edited.
        intent.partial_base.get_or_insert(base).plugins = base.plugins;
    }
    intent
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
