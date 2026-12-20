pub(super) use crate::content::sync_conflicts::apply::retention::addition::verify;

pub(crate) type ResolvedAdditions =
    std::collections::BTreeMap<git2::Oid, crate::sync_git_snapshot::ResolvedAddition>;

#[cfg(test)]
pub(super) mod tests;
