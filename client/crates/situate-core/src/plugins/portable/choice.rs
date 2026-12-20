use super::*;

impl Records {
    pub(crate) fn declared_version(&self, id: &str) -> io::Result<Option<String>> {
        #[derive(Deserialize)]
        struct Declaration {
            version: Option<String>,
        }
        let manifest = format!("plugins/{id}/code/plugin.json");
        let bytes = self
            .0
            .iter()
            .find(|e| e.path == manifest)
            .and_then(|e| e.bytes.as_deref())
            .ok_or_else(|| invalid("Missing plugin manifest"))?;
        let declaration: Declaration =
            serde_json::from_slice(bytes).map_err(|_| invalid("Invalid plugin version"))?;
        Ok(declaration.version)
    }

    // Only the editable files, loose objects and main tip may differ. In
    // particular, a source choice cannot change a retained migration selector.
    pub(crate) fn source_changes(&self, other: &Self, id: &str) -> Option<Vec<String>> {
        let code = format!("plugins/{id}/code/");
        let history = format!("plugins/{id}/.situate/history.git/");
        let main = format!("{history}refs/heads/main");
        let objects = format!("{history}objects/");
        let outside = |entry: &&Entry| {
            !entry.path.starts_with(&code)
                && entry.path != main
                && !entry
                    .path
                    .strip_prefix(&objects)
                    .is_some_and(|path| path.split('/').next().is_some_and(|name| name.len() == 2))
        };
        if self
            .0
            .iter()
            .filter(outside)
            .ne(other.0.iter().filter(outside))
        {
            return None;
        }
        let mut files = BTreeMap::new();
        for entry in self.0.iter().chain(&other.0) {
            if let Some((path, bytes)) = entry.path.strip_prefix(&code).zip(entry.bytes.as_deref())
                && files.insert(path, bytes) == Some(bytes)
            {
                files.remove(path);
            }
        }
        (!files.is_empty()).then(|| files.into_keys().map(str::to_owned).collect())
    }

    pub(crate) fn clean_source(&self, id: &str) -> io::Result<Option<sources::PackageRevision>> {
        let mut files = Entries::new();
        for entry in &self.0 {
            if classify(&entry.path, entry.bytes.is_none())? != Kind::Portable {
                return Ok(None);
            }
            files.insert(entry.path.as_str(), entry.bytes.as_deref());
        }
        let prefix = format!("plugins/{id}/code/");
        let mut package = None;
        self.validate_with_source_history(|plugin, incarnation, repo, head| {
            if plugin == id && matches_code_tree(repo, head, &files, &prefix)? {
                package = Some(sources::PackageRevision {
                    plugin_id: id.into(),
                    incarnation: Some(incarnation.into()),
                    revision: head.to_string(),
                });
            }
            Ok(())
        })?;
        Ok(package)
    }

    pub(crate) fn is_local_choice(
        &self,
        incoming: &Self,
        fork: &crate::sync_portable_plugins::DetachedSourceAncestry,
    ) -> io::Result<bool> {
        let id = &fork.plugin_id;
        if self.source_changes(incoming, id).is_none()
            || !matches!(self.existing_inactive_change(incoming)?, Some(ExistingPluginChange::Source { id: owner }) if owner == *id)
        {
            return Ok(false);
        }
        let mut valid = false;
        self.validate_with_source_history(|plugin, _, repo, head| {
            if plugin == id {
                let commit = repo.find_commit(head).map_err(io::Error::other)?;
                valid = commit.parent_count() == 1
                    && commit.parent_id(0).map_err(io::Error::other)? == fork.incoming.commit
                    && commit.tree_id() == fork.local.tree;
            }
            Ok(())
        })?;
        Ok(valid)
    }
}
