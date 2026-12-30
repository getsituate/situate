use serde::{Deserialize, Serialize};

/// The verified owner states of a workspace revision, independent of payload framing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerStates {
    pub files: [u8; 32],
    pub header: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<[u8; 32]>,
    pub conversations: [u8; 32],
    pub plugins: [u8; 32],
    pub drafts: [u8; 32],
}

impl OwnerStates {
    /// A shared base proves which version can be taken without merging within an owner.
    /// A divergent owner requires its own rule; this method never picks a winner for it.
    pub fn reconcile(self, local: Self, incoming: Self) -> Option<Self> {
        Some(Self {
            files: choose(self.files, local.files, incoming.files)?,
            header: choose(self.header, local.header, incoming.header)?,
            reads: choose(self.reads, local.reads, incoming.reads)?,
            conversations: choose(
                self.conversations,
                local.conversations,
                incoming.conversations,
            )?,
            plugins: choose(self.plugins, local.plugins, incoming.plugins)?,
            drafts: choose(self.drafts, local.drafts, incoming.drafts)?,
        })
    }
}

pub(crate) fn choose<T: Copy + Eq>(base: T, local: T, incoming: T) -> Option<T> {
    if local == incoming || incoming == base {
        Some(local)
    } else if local == base {
        Some(incoming)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_independent_changes_on_either_device() {
        let base = OwnerStates::default();
        let left = OwnerStates {
            files: [1; 32],
            plugins: [2; 32],
            ..base
        };
        let right = OwnerStates {
            header: [3; 32],
            conversations: [4; 32],
            drafts: [5; 32],
            ..base
        };
        let expected = OwnerStates {
            files: [1; 32],
            header: [3; 32],
            conversations: [4; 32],
            plugins: [2; 32],
            drafts: [5; 32],
            reads: None,
        };
        assert_eq!(base.reconcile(left, right), Some(expected));
        assert_eq!(base.reconcile(right, left), Some(expected));
        assert_eq!(base.reconcile(expected, expected), Some(expected));
    }

    #[test]
    fn refuses_divergence_without_an_owner_merge_rule() {
        let base = OwnerStates::default();
        let left = OwnerStates {
            conversations: [1; 32],
            ..base
        };
        let right = OwnerStates {
            conversations: [2; 32],
            files: [3; 32],
            ..base
        };
        assert!(base.reconcile(left, right).is_none());
    }
}
