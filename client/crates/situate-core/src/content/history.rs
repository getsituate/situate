use super::*;

mod file_log;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedEntry {
    pub path: String,
    pub revision: String,
    pub is_directory: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevisionChangeStatus {
    #[serde(rename = "A")]
    Added,
    #[serde(rename = "M")]
    Modified,
    #[serde(rename = "D")]
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionChange {
    pub path: String,
    pub status: RevisionChangeStatus,
}

impl ContentStore {
    /// Compares recorded file trees without reading blobs or inferring renames or authorship.
    pub fn changes_between_revisions(
        &self,
        before: &str,
        after: &str,
    ) -> Result<Vec<RevisionChange>> {
        for revision in [before, after] {
            if revision.len() != 40
                || !revision
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(ContentError::InvalidBase);
            }
        }
        let before = self.validated_revision(before)?;
        let after = self.validated_revision(after)?;
        let mut options = git2::DiffOptions::new();
        options.skip_binary_check(true);
        let diff = self.repo.diff_tree_to_tree(
            Some(&before.tree()?),
            Some(&after.tree()?),
            Some(&mut options),
        )?;
        let mut changes = Vec::new();
        for delta in diff.deltas() {
            let status = match delta.status() {
                git2::Delta::Added => RevisionChangeStatus::Added,
                git2::Delta::Modified => RevisionChangeStatus::Modified,
                git2::Delta::Deleted => RevisionChangeStatus::Deleted,
                _ => return Err(ContentError::InvalidPath),
            };
            let file = if status == RevisionChangeStatus::Deleted {
                delta.old_file()
            } else {
                delta.new_file()
            };
            let path = file
                .path()
                .and_then(|p| p.to_str())
                .ok_or(ContentError::InvalidPath)?;
            if path != WORKING_METHOD_PATH
                && path
                    .split('/')
                    .any(|name| paths::technical(name) || crate::ignored_files::is_ignored(name))
            {
                continue;
            }
            validate_path(path)?;
            if path.len() > 4096 || path.split('/').count() > 64 {
                return Err(ContentError::InvalidPath);
            }
            for file in [delta.old_file(), delta.new_file()] {
                if !matches!(
                    file.mode(),
                    git2::FileMode::Unreadable
                        | git2::FileMode::Blob
                        | git2::FileMode::BlobExecutable
                ) {
                    return Err(ContentError::InvalidPath);
                }
            }
            changes.push(RevisionChange {
                path: path.into(),
                status,
            });
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(changes)
    }

    /// Rejects an oversized blob before materializing its contents.
    pub fn read_revision_bounded(&self, path: &str, revision: &str, limit: u64) -> Result<Vec<u8>> {
        validate_path(path)?;
        let tree = self.validated_revision(revision)?.tree()?;
        let entry = tree.get_path(Path::new(path))?;
        let (size, kind) = self.repo.odb()?.read_header(entry.id())?;
        if !matches!(entry.filemode(), 0o100644 | 0o100755)
            || kind != git2::ObjectType::Blob
            || size as u64 > limit
        {
            return Err(ContentError::History(
                "native.content.history.unavailable".into(),
            ));
        }
        Ok(self.repo.find_blob(entry.id())?.content().to_vec())
    }

    pub fn list_revision(&self, revision: &str) -> Result<Vec<ContentEntry>> {
        let tree = self.validated_revision(revision)?.tree()?;
        let mut entries = Vec::new();
        tree_entries(&tree, &self.repo, "", &mut entries)?;
        Ok(entries)
    }

    pub fn read_file_revision(&self, path: &str, revision: &str) -> Result<Vec<u8>> {
        let historical = self.resolved_revision_path(path, revision)?;
        self.read_revision(&historical, revision)
    }

    pub fn file_history(&self, path: &str) -> Result<Vec<HistoryEntry>> {
        self.history_for_path(path, None)
    }

    pub fn historical_file_history(&self, path: &str, revision: &str) -> Result<Vec<HistoryEntry>> {
        let anchor = self.validated_revision(revision)?;
        anchor.tree()?.get_path(Path::new(path))?;
        if anchor.id().to_string() != revision {
            return Err(ContentError::InvalidReview);
        }
        self.history_for_path(path, Some(anchor.id()))
    }

    pub fn deleted_files(&self) -> Result<Vec<DeletedEntry>> {
        let current = self.list()?;
        let current_paths: std::collections::HashSet<_> =
            current.iter().map(|entry| entry.path.as_str()).collect();
        let mut newer: Option<lineage::HistoryCommit<'_>> = None;
        let mut seen = std::collections::HashSet::new();
        let mut deleted = Vec::new();
        self.visit_local_history(|commit, remaining| {
                let mut entries = if let Some(newer) = &newer {
                    tree_facts::changed_old_entries(
                        &self.repo,
                        commit.commit.tree_id(),
                        newer.commit.tree_id(),
                        remaining,
                    )?
                } else {
                    let image = lineage::tree_image(&self.repo, commit.commit.tree_id())?;
                    *remaining = remaining
                        .checked_sub(image.len())
                        .ok_or_else(history_records::invalid)?;
                    image
                        .into_iter()
                        .map(|(path, entry)| ContentEntry {
                            path,
                            is_directory: entry.is_none(),
                        })
                        .collect()
                };
                if let Some(lineage::HistoryCommit {fact:history_records::Fact::Merge {operations,..}, ..}) = &newer {
                    for op in operations {
                        if let history_records::Operation::Delete {source} = op {
                            let old = commit.commit.tree()?.get_path(Path::new(source))?;
                            entries.push(ContentEntry {path:source.clone(),is_directory:old.filemode()==0o040000});
                        }
                    }
                }
                for entry in entries {
                    if entry.path == ".situate" {
                        continue;
                    }
                    if let Some(newer) = &newer {
                        if newer.operations().iter().any(|op| matches!(op, history_records::Operation::Move {source,..} if history_records::below(&entry.path,source))) {
                            continue;
                        }
                        if newer.prior_path(&entry.path).is_some() {
                            match newer.commit.tree()?.get_path(Path::new(&entry.path)) {
                                Ok(_) => continue,
                                Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                                Err(error) => return Err(error.into()),
                            }
                        }
                    } else if current_paths.contains(entry.path.as_str()) {
                        continue;
                    }
                    if !seen.insert(entry.path.clone()) {
                        continue;
                    }
                    let revision = if matches!(commit.fact, history_records::Fact::Boundary { .. })
                    {
                        commit.commit.parent_id(0)?
                    } else {
                        commit.commit.id()
                    };
                    deleted.push(DeletedEntry {
                        path: entry.path,
                        revision: revision.to_string(),
                        is_directory: entry.is_directory,
                    });
                }
                newer = Some(commit);
                Ok(())
            },
        )?;
        Ok(deleted)
    }

    /// An explicit restoration of pending editor text after external deletion.
    /// It never replaces a newly occupied path and keeps failed recovery text.
    pub fn restore_draft(
        &mut self,
        path: &str,
        base: &TextVersion,
        text: &str,
    ) -> Result<SaveOutcome> {
        if version(&base.text)?.revision != base.revision {
            return Err(ContentError::InvalidBase);
        }
        let (parent, name) = self.parent(path)?;
        require_absent(&parent, &name, "native.content.restore.occupied")?;
        if is_markdown(path) && crate::metadata::requires_identity_confirmation(&base.text, text) {
            return Err(ContentError::InvalidReview);
        }
        let metadata = crate::metadata::inspect(if is_markdown(path) { &base.text } else { "" });
        let identities: std::collections::HashSet<_> =
            metadata.tasks.into_iter().map(|task| task.id).collect();
        for entry in self.list()? {
            if identities.is_empty() || entry.is_directory || !is_markdown(&entry.path) {
                continue;
            }
            let current = self.read_text(&entry.path)?;
            let metadata = crate::metadata::inspect(&current.text);
            if metadata
                .tasks
                .iter()
                .any(|task| identities.contains(&task.id))
            {
                return Err(ContentError::InvalidReview);
            }
        }
        // Do not let an unrelated request replace retained recovery text.
        if let Some(retained) = self.drafts()?.into_iter().find(|draft| draft.path == path)
            && (retained.base.as_ref() != Some(base) || retained.text != text)
        {
            return Err(ContentError::InvalidReview);
        }
        self.stage_draft(&Draft {
            path: path.into(),
            base: Some(base.clone()),
            text: text.into(),
        })?;
        self.record_external_changes()?;
        let temp = temporary_file(&parent, text.as_bytes())?;
        let written = version(text)?;
        let identity = text_writes::pin_stage(&parent, &temp)?;
        let boundary = self.begin_text_write(path, None, text)?;
        publish_new_file(&parent, &temp, &name)?;
        self.finish_text_write(
            path,
            written,
            "native.history.restoreDraft",
            boundary,
            &identity,
            &parent,
        )
    }

    pub fn resolved_revision_path(&self, path: &str, revision: &str) -> Result<String> {
        validate_path(path)?;
        let anchor = self.validated_revision(revision)?.id();
        let mut path = path.to_owned();
        let mut found = false;
        let mut newer_completed = false;
        let mut resolved = None;
        self.visit_revision_history(Some(anchor), |entry, _| {
            if resolved.is_some() {
                return Ok(());
            }
            let present = match entry.commit.tree()?.get_path(Path::new(&path)) {
                Ok(_) => true,
                Err(error) if error.code() == git2::ErrorCode::NotFound => false,
                Err(error) => return Err(error.into()),
            };
            if !present && found {
                return Err(ContentError::InvalidReview);
            }
            found |= present;
            if entry.commit.id().to_string() == revision {
                if !present {
                    return Err(ContentError::InvalidReview);
                }
                resolved = Some(path.clone());
                return Ok(());
            }
            if let history_records::Fact::Boundary { operation, .. } = &entry.fact
                && operation.affects(&path)
                && !newer_completed
            {
                return Err(ContentError::History(
                    "native.content.reference.moveUncertain".into(),
                ));
            }
            if found {
                path = entry.prior_path(&path).ok_or(ContentError::InvalidReview)?;
            }
            newer_completed = entry.operation.is_some();
            Ok(())
        })?;
        resolved.ok_or(ContentError::InvalidReview)
    }
}

fn tree_entries(
    tree: &git2::Tree<'_>,
    repo: &Repository,
    prefix: &str,
    output: &mut Vec<ContentEntry>,
) -> Result<()> {
    for entry in tree {
        let name = entry.name()?;
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let directory = entry.kind() == Some(git2::ObjectType::Tree);
        paths::validate_tree_path(&path, directory)?;
        output.push(ContentEntry {
            path: path.clone(),
            is_directory: directory,
        });
        if directory {
            tree_entries(&repo.find_tree(entry.id())?, repo, &path, output)?;
        }
    }
    Ok(())
}
