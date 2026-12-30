use super::*;
use git2::ObjectType;
use history_records::{direct_write, invalid};

pub(crate) const INTENT: &str = "text-write-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::content) struct Intent {
    parent: String,
    tree: String,
    path: String,
}

impl Intent {
    pub(super) fn persist(
        store: &ContentStore,
        parent: Oid,
        tree: Oid,
        path: &str,
    ) -> Result<Self> {
        history_records::record_path(path)?;
        let intent = Self {
            parent: parent.to_string(),
            tree: tree.to_string(),
            path: path.into(),
        };
        let dir = store.intent_dir();
        let stage = temporary_file(dir, &intent.bytes()?)?;
        publish_new_file(dir, &stage, INTENT)?;
        #[cfg(test)]
        interrupt(10)?;
        sync_dir(dir)?;
        Ok(intent)
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| invalid())?;
        let mut record = Oid::hash_object(ObjectType::Blob, &bytes)?
            .as_bytes()
            .to_vec();
        record.extend(bytes);
        Ok(record)
    }

    fn check(&self, dir: &Dir) -> Result<()> {
        if read_file_bounded(dir, INTENT, history_records::MAX_RECORD_BYTES as u64)?.0
            != self.bytes()?
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn clear(&self, dir: &Dir) -> Result<()> {
        self.check(dir)?;
        dir.remove_file(INTENT)?;
        sync_dir(dir)?;
        Ok(())
    }

    pub(super) fn tree(&self, parent: Oid, path: &str) -> Result<Oid> {
        if self.parent != parent.to_string() || self.path != path {
            return Err(ContentError::InvalidBase);
        }
        Ok(Oid::from_str(&self.tree)?)
    }

    pub(super) fn publish(
        &self,
        store: &ContentStore,
        parent: &git2::Commit<'_>,
        tree: &git2::Tree<'_>,
        summary: &str,
    ) -> Result<Oid> {
        let repo = &store.repo;
        let dir = &store.history_dir;
        let message = Envelope {
            version: 1,
            parent_tree: Some(parent.tree_id().to_string()),
            result_tree: tree.id().to_string(),
            fact: Fact::Change,
        }
        .message(summary)?;
        let author = Signature::now("Situate", "content@situate.invalid")?;
        let raw = repo.commit_create_buffer(&author, &author, &message, tree, &[parent])?;
        let (headers, message) = std::str::from_utf8(&raw)
            .map_err(|_| invalid())?
            .split_once("\n\n")
            .ok_or_else(invalid)?;
        let path = serde_json::to_string(&self.path).map_err(|_| invalid())?;
        let body = format!("{headers}\nsituate-write {path}\n\n{message}");
        let id = git_storage::write_object(repo, ObjectType::Commit, body.as_bytes())?;
        git_storage::sync_history(dir)?;
        crate::plugins::sync_source_objects(repo)?;
        self.check(store.intent_dir())?;
        let head = repo.current()?;
        repo.reference_matching(head.name()?, id, true, parent.id(), "")?;
        git_storage::sync_published_ref(dir)?;
        #[cfg(test)]
        interrupt(9)?;
        self.clear(store.intent_dir())?;
        Ok(id)
    }
}

// Only the exact first child can acknowledge this save. Never replay the write.
pub(in crate::content) fn recover_write(store: &ContentStore) -> Result<()> {
    let repo = &store.repo;
    let dir = &store.history_dir;
    let bytes = match read_file_bounded(
        store.intent_dir(),
        INTENT,
        history_records::MAX_RECORD_BYTES as u64,
    ) {
        Ok((bytes, _)) => bytes,
        Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let intent: Intent =
        serde_json::from_slice(bytes.get(20..).ok_or_else(invalid)?).map_err(|_| invalid())?;
    if intent.bytes()? != bytes {
        return Err(invalid());
    }
    history_records::record_path(&intent.path)?;
    let parent = Oid::from_str(&intent.parent)?;
    let tree = Oid::from_str(&intent.tree)?;
    let head = repo.current()?.peel_to_commit()?;
    let mut cursor = head.clone();
    let mut suffix = lineage::ForwardRange::new();
    while cursor.id() != parent {
        if cursor.parent_count() != 1 {
            return Err(invalid());
        }
        if cursor.parent_id(0)? == parent
            && cursor.tree_id() == tree
            && direct_write(&cursor)?
                == Some(Operation::Write {
                    path: intent.path.clone(),
                })
        {
            lineage::completed_operation(repo, &cursor)?;
            git_storage::sync_history(dir)?;
            return intent.clear(store.intent_dir());
        }
        suffix.push(cursor.id())?;
        cursor = cursor.parent(0)?;
    }
    let mut path = intent.path.clone();
    let mut sealed = false;
    let mut matching_boundary = false;
    suffix.visit(repo, &mut |id| {
        let entry = lineage::HistoryCommit::read(repo, repo.find_commit(id)?)?;
        sealed |= matching_boundary && matches!(entry.fact, Fact::Interrupted);
        matching_boundary = matches!(&entry.fact, Fact::Boundary { operation: Operation::Write { path: selected }, expected_tree, .. }
            if selected == &path && expected_tree == &intent.tree);
        sealed |= matching_boundary && head.id() == id;
        if let Some(Operation::Move { source, destination }) = &entry.operation
            && history_records::below(&path, source) {
            path = format!("{destination}{}", &path[source.len()..]);
        }
        Ok(())
    })?;
    if !sealed {
        // A legacy writer may itself have crashed. Seal its boundary first;
        // the next observation will record disk state after both interruptions.
        let parent = if matches!(Envelope::read(&head)?.fact, Fact::Boundary { .. }) {
            let id = git_storage::commit_fact(
                repo,
                dir,
                &head.tree()?,
                &[&head],
                "native.history.interruptedChanges",
                Fact::Interrupted,
            )?;
            repo.find_commit(id)?
        } else {
            head
        };
        git_storage::commit_fact(
            repo,
            dir,
            &parent.tree()?,
            &[&parent],
            "native.history.operationBoundary",
            Fact::Boundary {
                operation: Operation::Write { path },
                expected_tree: intent.tree.clone(),
                patches: Vec::new(),
            },
        )?;
    }
    git_storage::sync_history(dir)?;
    intent.clear(store.intent_dir())
}
