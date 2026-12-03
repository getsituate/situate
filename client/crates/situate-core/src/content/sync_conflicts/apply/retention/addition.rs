use super::super::{Choice, automatic::automatic_choices, named_copy, reviewed_layout};
use crate::{
    content::{
        Result,
        git_snapshot::{invalid, portable_name},
        lineage::tree_image,
        paths,
        sync_conflicts::{Proposal, plan_conflicts},
    },
    sync_git_snapshot::{ADDITION_MESSAGE, ResolvedCopy},
};
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};

const MAX_WITNESS_BYTES: usize = 64 * 1024;
const MAX_COPIES: usize = 256;

#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Witness {
    projection: String,
    label: String,
    pub(crate) copies: Vec<ResolvedCopy>,
}

impl Witness {
    pub(crate) fn read(message: &str, projection: Oid) -> Result<Self> {
        let encoded = message
            .strip_prefix(ADDITION_MESSAGE)
            .filter(|s| s.len() <= MAX_WITNESS_BYTES)
            .ok_or_else(invalid)?;
        let witness: Self = serde_json::from_str(encoded).map_err(|_| invalid())?;
        if witness.projection != projection.to_string()
            || witness.copies.len() > MAX_COPIES
            || witness.message()? != message
        {
            return Err(invalid());
        }
        Ok(witness)
    }

    fn message(&self) -> Result<String> {
        let json = serde_json::to_string(self).map_err(|_| invalid())?;
        if json.len() > MAX_WITNESS_BYTES {
            return Err(invalid());
        }
        Ok(format!("{ADDITION_MESSAGE}{json}"))
    }

    pub(crate) fn commit_body(&self, tree: Oid, local: Oid, incoming: Oid) -> Result<String> {
        let identity = "Situate <content@situate.invalid> 0 +0000";
        Ok(format!(
            "tree {tree}\nparent {local}\nparent {incoming}\nauthor {identity}\ncommitter {identity}\n\n{}",
            self.message()?
        ))
    }

    pub(crate) fn verify(
        &self,
        repo: &Repository,
        local: Oid,
        incoming: Oid,
        tree: Oid,
        projection: Oid,
    ) -> Result<()> {
        if *self != Self::replay(repo, local, incoming, tree, projection, &self.label)? {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn replay(
        repo: &Repository,
        local: Oid,
        incoming: Oid,
        tree: Oid,
        projection: Oid,
        label: &str,
    ) -> Result<Self> {
        // These planning and naming rules determine the v1 witness.
        portable_name(label)?;
        if paths::validate_portable_path(label)?.len() != 1 {
            return Err(invalid());
        }
        let plan = plan_conflicts(repo, local, repo, incoming)?;
        let choices = automatic_choices(repo, repo, &plan, label).map_err(|_| invalid())?;
        let (layout, _, preserves_local) =
            reviewed_layout(repo, repo, &plan, &choices).map_err(|_| invalid())?;
        if !preserves_local || tree_image(repo, tree)? != layout.image {
            return Err(invalid());
        }
        let mut copies = Vec::new();
        for resolution in choices {
            let Choice::KeepBoth { incoming_name } = resolution.choice else {
                continue;
            };
            let row = &plan.entries[resolution.entry];
            let Proposal::Review(reason) = &row.proposal else {
                return Err(invalid());
            };
            let (primary, copy) =
                named_copy(resolution.entry, row, reason, &incoming_name).map_err(|_| invalid())?;
            let source = row.incoming.version().ok_or_else(invalid)?;
            if copies.len() == MAX_COPIES {
                return Err(invalid());
            }
            copies.push(ResolvedCopy {
                incoming_source_path: source.path.clone(),
                primary_path: primary.path.clone(),
                copy_path: copy.path,
            });
        }
        copies.sort_unstable_by(|a, b| a.incoming_source_path.cmp(&b.incoming_source_path));
        if copies
            .windows(2)
            .any(|pair| pair[0].incoming_source_path == pair[1].incoming_source_path)
        {
            return Err(invalid());
        }
        Ok(Self {
            projection: projection.to_string(),
            label: label.to_owned(),
            copies,
        })
    }
}
