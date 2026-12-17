use super::*;
use history_records::{Fact, Operation, below};
use lineage::{Ancestry, HistoryCommit};

type State = Option<(String, Oid)>;

fn state(commit: &git2::Commit<'_>, path: &str) -> Result<State> {
    match commit.tree()?.get_path(Path::new(path)) {
        Ok(entry) if matches!(entry.filemode(), 0o100644 | 0o100755 | 0o040000) => {
            Ok(Some((path.to_owned(), entry.id())))
        }
        Ok(_) => Err(ContentError::InvalidPath),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn record_change(
    result: &mut Vec<HistoryEntry>,
    entry: &HistoryCommit<'_>,
    current: &State,
    previous: &State,
) -> Result<()> {
    if current != previous && !matches!(entry.fact, Fact::Boundary { .. }) {
        result.push(HistoryEntry {
            deleted: current.is_none(),
            path: current
                .as_ref()
                .or(previous.as_ref())
                .map(|(path, _)| path.clone()),
            revision: entry.commit.id().to_string(),
            message: history_records::summary(&entry.commit)?,
            timestamp: entry.commit.time().seconds(),
        });
    }
    Ok(())
}

fn affects_at_boundary(entry: &HistoryCommit<'_>, path: &str) -> bool {
    matches!(&entry.fact, Fact::Boundary { operation, .. } if operation.affects(path))
}

fn uncertain() -> ContentError {
    ContentError::History("native.content.reference.moveUncertain".into())
}

impl ContentStore {
    pub(super) fn history_for_path(
        &self,
        path: &str,
        revision: Option<Oid>,
    ) -> Result<Vec<HistoryEntry>> {
        validate_path(path)?;
        self.admit_lineage()?;
        let mut commit = crate::content::git_storage::file_head(&self.repo)?.peel_to_commit()?;
        // Only a historical selection needs to replay descendants in chronological order.
        let mut descendants = Ancestry::default();
        if let Some(revision) = revision {
            descendants = self.checked_ancestry(commit.id(), revision, |_| Ok(()))?;
            commit = self.repo.find_commit(revision)?;
        }
        let mut entry = HistoryCommit::read(&self.repo, commit)?;
        let mut current = state(&entry.commit, path)?;
        let mut result = self.changes_after_anchor(path, &entry, &current, descendants)?;
        let mut path = path.to_owned();
        loop {
            let Some(prior) = entry.prior_path(&path) else {
                if current.is_some() {
                    record_change(&mut result, &entry, &current, &None)?;
                    break;
                }
                // A query starting at a deletion still shows its preimage.
                if entry.commit.parent_count() == 0 {
                    return Err(ContentError::InvalidReview);
                }
                let parent = HistoryCommit::read(&self.repo, entry.commit.parent(0)?)?;
                let previous = state(&parent.commit, &path)?;
                record_change(&mut result, &entry, &current, &previous)?;
                entry = parent;
                current = previous;
                continue;
            };
            path = prior;
            if entry.commit.parent_count() == 0 {
                record_change(&mut result, &entry, &current, &None)?;
                break;
            }
            let parent = HistoryCommit::read(&self.repo, entry.commit.parent(0)?)?;
            if entry.operation.is_none() && affects_at_boundary(&parent, &path) {
                return Err(uncertain());
            }
            let previous = state(&parent.commit, &path)?;
            record_change(&mut result, &entry, &current, &previous)?;
            if current.is_some() && previous.is_none() {
                break;
            }
            entry = parent;
            current = previous;
        }
        Ok(result)
    }

    fn changes_after_anchor(
        &self,
        path: &str,
        anchor: &HistoryCommit<'_>,
        initial: &State,
        descendants: Ancestry,
    ) -> Result<Vec<HistoryEntry>> {
        let mut result = Vec::new();
        let mut path = path.to_owned();
        let mut previous = initial.clone();
        let mut pending = affects_at_boundary(anchor, &path);
        descendants.visit(&self.repo, |id, second| {
            let mut entry = HistoryCommit::read(&self.repo, self.repo.find_commit(id)?)?;
            if second {
                entry.follow_incoming(&self.repo)?;
            }
            // Validate the chain to HEAD, but never follow a reused path past deletion.
            if previous.is_none() {
                return Ok(());
            }
            if pending && entry.operation.is_none() {
                return Err(uncertain());
            }
            pending = affects_at_boundary(&entry, &path);
            for operation in entry.operations() {
                match operation {
                    Operation::Move {
                        source,
                        destination,
                    } if below(&path, source) => {
                        path = format!("{destination}{}", &path[source.len()..]);
                        break;
                    }
                    Operation::Delete { source } if below(&path, source) => {
                        record_change(&mut result, &entry, &None, &previous)?;
                        previous = None;
                        return Ok(());
                    }
                    _ => {}
                }
            }
            let current = state(&entry.commit, &path)?;
            record_change(&mut result, &entry, &current, &previous)?;
            previous = current;
            Ok(())
        })?;
        if pending {
            return Err(uncertain());
        }
        result.reverse();
        Ok(result)
    }
}
