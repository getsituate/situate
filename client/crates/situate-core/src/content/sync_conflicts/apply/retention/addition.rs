use super::super::{
    BlobSource, Choice,
    automatic::{MAX_WRITES, automatic_choices, project_copy, proven_writes},
    named_copy, reviewed_layout, verified_blob,
};
use crate::{
    content::{
        Result,
        git_snapshot::{invalid, portable_name},
        lineage::tree_image,
        paths,
        sync_conflicts::{Proposal, plan_conflicts},
    },
    sync_git_snapshot::{ADDITION_MESSAGE, ResolvedAddition, ResolvedCopy},
};
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

const MAX_WITNESS_BYTES: usize = 64 * 1024;
const MAX_COPIES: usize = 256;

#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Witness {
    projection: String,
    label: String,
    pub(crate) copies: Vec<ResolvedCopy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity_projection: Option<IdentityProjection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) writes: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
enum IdentityProjection {
    #[serde(rename = "task-ids-v1")]
    TaskIdsV1,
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
            || witness.writes.len() > MAX_WRITES
            || witness.writes.windows(2).any(|pair| pair[0] >= pair[1])
            || witness
                .writes
                .iter()
                .any(|path| paths::validate_portable_path(path).is_err())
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
        if repo.find_commit(projection)?.tree_id() != tree
            || *self
                != Self::replay(
                    repo,
                    local,
                    incoming,
                    projection,
                    &self.label,
                    self.identity_projection.is_some(),
                    !self.writes.is_empty(),
                )?
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn replay(
        repo: &Repository,
        local: Oid,
        incoming: Oid,
        projection: Oid,
        label: &str,
        regenerate_ids: bool,
        include_writes: bool,
    ) -> Result<Self> {
        // These planning and naming rules determine the v1 witness.
        portable_name(label)?;
        if paths::validate_portable_path(label)?.len() != 1 {
            return Err(invalid());
        }
        let plan = plan_conflicts(repo, local, repo, incoming)?;
        let choices = automatic_choices(repo, repo, &plan, label).map_err(|_| invalid())?;
        let writes = if include_writes {
            proven_writes(repo, repo, &plan)?
        } else {
            Default::default()
        };
        let (layout, _, preserves_local) =
            reviewed_layout(repo, repo, &plan, &choices, regenerate_ids, &writes)
                .map_err(|_| invalid())?;
        if !preserves_local
            || tree_image(repo, repo.find_commit(projection)?.tree_id())? != layout.image
        {
            return Err(invalid());
        }
        for (blob, source) in layout.blobs {
            if let BlobSource::Generated(bytes) = source
                && verified_blob(repo, blob)?.content() != bytes.as_ref()
            {
                return Err(invalid());
            }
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
            identity_projection: layout
                .rewrote_identities
                .then_some(IdentityProjection::TaskIdsV1),
            writes: writes.into_iter().collect(),
        })
    }
}

#[derive(Debug)]
pub struct ResolvedCopyBlobs {
    pub source_blob: Oid,
    pub copy_blob: Oid,
    pub identities: HashMap<String, String>,
}

impl ResolvedAddition {
    /// Reads the retained source and the exact projected sibling. Equality does
    /// not authorize live installation or replacement of either file.
    pub fn copy_blobs(&self, repo: &Repository, copy: &ResolvedCopy) -> Result<ResolvedCopyBlobs> {
        if !self.copies.contains(copy) {
            return Err(invalid());
        }
        let source = repo
            .find_commit(self.incoming_source)?
            .tree()?
            .get_path(Path::new(&copy.incoming_source_path))?;
        let projected = repo
            .find_commit(self.projection)?
            .tree()?
            .get_path(Path::new(&copy.copy_path))?;
        if !matches!(source.filemode_raw(), 0o100644 | 0o100755)
            || source.filemode_raw() != projected.filemode_raw()
        {
            return Err(invalid());
        }
        let source_blob = source.id();
        let copy_blob = projected.id();
        let identities = if source_blob == copy_blob {
            HashMap::new()
        } else {
            let input = verified_blob(repo, source_blob)?;
            let replay = project_copy(
                self.local_predecessor,
                self.incoming_source,
                &copy.incoming_source_path,
                &copy.copy_path,
                input.content(),
            )
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
            if replay.source.as_bytes() != verified_blob(repo, copy_blob)?.content() {
                return Err(invalid());
            }
            replay.identities.into_iter().collect()
        };
        Ok(ResolvedCopyBlobs {
            source_blob,
            copy_blob,
            identities,
        })
    }
}
