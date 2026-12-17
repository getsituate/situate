use super::*;
use crate::{content::git_storage, durable_storage::open_workspace_marker};
use git2::{Oid, Repository};

// This local marker is never a portable record. In particular an empty or
// incomplete incoming objects/ directory cannot borrow a matching workspace ID.
pub(super) const SHARED: &str = "workspace-objects";

fn workspace_marker(history: &Path) -> Option<&Path> {
    let owner = history.parent()?.parent()?;
    let package = if owner.parent()?.ends_with("plugins") {
        owner
    } else if owner.ends_with("config") || owner.ends_with("data") {
        owner.parent()?
    } else if owner.parent()?.ends_with("drafts") && canonical_uuid(owner.file_name()?.to_str()?) {
        owner.parent()?.parent()?
    } else {
        return None;
    };
    let marker = package.parent()?.parent()?;
    (history.parent()?.ends_with(".situate")
        && package.parent()?.ends_with("plugins")
        && valid_id(package.file_name()?.to_str()?)
        && marker.ends_with(".situate"))
    .then_some(marker)
}

fn workspace_repo(marker: &Dir, path: &Path) -> io::Result<Repository> {
    let directory = marker.open_dir_nofollow("history.git")?;
    let objects = directory.open_dir_nofollow("objects")?;
    if !matches!(directory.symlink_metadata("commondir"),Err(e) if e.kind()==io::ErrorKind::NotFound)
    {
        return Err(invalid("Unexpected workspace history location"));
    }
    if let Some(info) = optional_child(&objects, "info").map_err(io::Error::other)?
        && info.entries()?.next().is_some()
    {
        return Err(invalid("Unsupported Git object location"));
    }
    let repo = Repository::open_bare(path.join("history.git")).map_err(io::Error::other)?;
    let handle = same_file::Handle::from_file(directory.into_std_file())?;
    if same_file::Handle::from_path(repo.path())? != handle
        || same_file::Handle::from_path(repo.commondir())? != handle
    {
        return Err(invalid("Unexpected workspace history"));
    }
    Ok(repo)
}

fn is_shared(dir: &Dir) -> io::Result<bool> {
    match dir.symlink_metadata(SHARED) {
        Ok(meta) if meta.is_file() && !meta.is_symlink() && meta.len() == 0 => Ok(true),
        Ok(_) => Err(invalid("Invalid plugin history binding")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn mark_shared(dir: &Dir) -> io::Result<()> {
    write(dir, SHARED, b"")?;
    sync_directory(dir)
}

fn ensure_workspace(root: &Path, marker: &Dir) -> io::Result<()> {
    if optional_child(marker, "history.git")
        .map_err(io::Error::other)?
        .is_none()
        && marker.try_exists(situate_migrations::WORKSPACE_METADATA_FILE)?
        && serde_json::from_slice::<serde_json::Value>(&read(
            marker,
            situate_migrations::WORKSPACE_METADATA_FILE,
            situate_migrations::WORKSPACE_METADATA_LIMIT,
        )?)
        .map_err(io::Error::other)?["minimumReaderEpoch"]
            .as_u64()
            .is_some_and(|epoch| epoch >= 4)
    {
        // The first plugin may be created before the first file view.
        drop(crate::content::ContentStore::open(root).map_err(io::Error::other)?);
    }
    Ok(())
}

pub(crate) fn bind_source_history(repo: &Repository, history_path: &Path) -> io::Result<()> {
    let Some(path) = workspace_marker(history_path) else {
        return Ok(());
    };
    let root = path.parent().ok_or_else(|| invalid("Missing workspace"))?;
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    let new = repo
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with("history-init-"));
    if !new && !is_shared(&dir)? {
        return Ok(());
    }
    let root = root.canonicalize()?;
    let marker = open_workspace_marker(&root)?;
    if new {
        ensure_workspace(&root, &marker)?;
        if optional_child(&marker, "history.git")
            .map_err(io::Error::other)?
            .is_none()
        {
            return Ok(());
        }
        mark_shared(&dir)?;
    }
    let workspace = workspace_repo(&marker, &root.join(".situate"))?;
    repo.set_odb(&workspace.odb().map_err(io::Error::other)?)
        .map_err(io::Error::other)?;
    Ok(())
}

pub(crate) fn sync_source_objects(repo: &Repository) -> io::Result<()> {
    if let Some(path) = workspace_marker(repo.path())
        && is_shared(&Dir::open_ambient_dir(repo.path(), ambient_authority())?)?
    {
        let marker =
            open_workspace_marker(path.parent().ok_or_else(|| invalid("Missing workspace"))?)?;
        git_storage::sync_loose_objects(&marker.open_dir_nofollow("history.git")?)
            .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Import installed histories under the exclusive migration backup. The
/// workspace object database must already exist. Repeating the import is safe.
pub fn migrate_workspace_history(root: &Path) -> io::Result<()> {
    import(&open_workspace_marker(root)?, &root.join(".situate"), true)
}

#[cfg(target_os = "macos")]
pub(crate) fn import_workspace_sources(marker: &Dir, path: &Path) -> io::Result<()> {
    import(marker, path, false)
}

fn import(marker: &Dir, path: &Path, migration: bool) -> io::Result<()> {
    let Some(packages) = optional_child(marker, "plugins").map_err(io::Error::other)? else {
        return Ok(());
    };
    let history = marker.open_dir_nofollow("history.git")?;
    crate::content::reject_links(&history).map_err(io::Error::other)?;
    let repo = workspace_repo(marker, path)?;
    for id in directory_names(&packages, valid_id).map_err(io::Error::other)? {
        import_package(
            &packages.open_dir_nofollow(&id)?,
            &id,
            &repo,
            &history,
            migration,
        )?;
    }
    Ok(())
}

pub(crate) fn import_staged_package(
    root: &Path,
    marker: &Dir,
    packages: &Dir,
    id: &str,
) -> io::Result<()> {
    ensure_workspace(root, marker)?;
    if let Some(history) = optional_child(marker, "history.git").map_err(io::Error::other)? {
        crate::content::reject_links(&history).map_err(io::Error::other)?;
        let repo = workspace_repo(marker, &root.join(".situate"))?;
        import_package(&packages.open_dir_nofollow(id)?, id, &repo, &history, false)?;
    }
    Ok(())
}

fn import_package(
    package: &Dir,
    id: &str,
    workspace: &Repository,
    history_dir: &Dir,
    migration: bool,
) -> io::Result<()> {
    let import = |dir: &Dir, owner: &str, scope| {
        let Some(marker) = optional_child(dir, ".situate").map_err(io::Error::other)? else {
            return Ok(());
        };
        let source = marker.open_dir_nofollow("history.git")?;
        let path = format!("plugins/{owner}/.situate/history.git");
        import_history(&source, &path, scope, workspace, history_dir, migration)
    };
    import(package, id, history::Scope::Source)?;
    for area in ["config", "data"] {
        if let Some(dir) = optional_child(package, area).map_err(io::Error::other)? {
            import(&dir, &format!("{id}/{area}"), history::Scope::Text)?;
        }
    }
    if let Some(dir) = optional_child(package, "drafts").map_err(io::Error::other)? {
        for uuid in directory_names(&dir, canonical_uuid).map_err(io::Error::other)? {
            import(
                &dir.open_dir_nofollow(&uuid)?,
                &format!("{id}/drafts/{uuid}"),
                history::Scope::Draft,
            )?;
        }
    }
    Ok(())
}

fn import_history(
    source: &Dir,
    path: &str,
    scope: history::Scope,
    workspace: &Repository,
    history_dir: &Dir,
    migration: bool,
) -> io::Result<()> {
    let bound = is_shared(source)?;
    if bound && !migration {
        return Err(invalid("Unexpected incoming history binding"));
    }
    let mut entries = Vec::new();
    scan(
        source,
        path,
        &mut entries,
        &mut EntryBudget::new(),
        &mut HashSet::new(),
        false,
    )?;
    let files: Entries = entries
        .iter()
        .map(|e| (e.path.as_str(), e.bytes.as_deref()))
        .collect();
    let roots = selectors(&files, path)?;
    let mut limit = MAX_INFLATED;
    let repo = if migration {
        // Preserve even interrupted writes not yet reachable from any ref.
        history::loose_objects(&files, path, scope, &mut limit)?.0
    } else {
        history::validate(&files, path, scope, None, &mut limit)?.0
    };
    let mut remaining = MAX_INFLATED;
    git::revisions::walk(
        if bound { workspace } else { &repo },
        roots,
        &mut remaining,
        |_, _, _| Ok(()),
    )?;
    let from = repo.odb().map_err(io::Error::other)?;
    let to = workspace.odb().map_err(io::Error::other)?;
    let prefix = format!("{path}/objects/");
    let mut remove = BTreeMap::<_, Vec<_>>::new();
    for (&name, &data) in &files {
        let Some((name, data)) = name.strip_prefix(&prefix).zip(data) else {
            continue;
        };
        let (fanout, file) = name
            .split_once('/')
            .ok_or_else(|| invalid("Invalid plugin object name"))?;
        let id = Oid::from_str(&format!("{fanout}{file}")).map_err(io::Error::other)?;
        let item = from.read(id).map_err(io::Error::other)?;
        if !bound
            && git_storage::write_object(workspace, item.kind(), item.data())
                .map_err(io::Error::other)?
                != id
        {
            return Err(invalid("Unexpected plugin object"));
        }
        let stored = to.read(id).map_err(io::Error::other)?;
        if stored.kind() != item.kind() || stored.data() != item.data() {
            return Err(invalid("Workspace object does not match plugin history"));
        }
        remove.entry(fanout).or_default().push((file, data));
    }
    // Durable switch before cleanup: a retry can verify the remaining loose
    // objects against the complete shared copy even after partial removal.
    if !bound {
        git_storage::sync_loose_objects(history_dir).map_err(io::Error::other)?;
        mark_shared(source)?;
    }
    let objects = source.open_dir_nofollow("objects")?;
    for (name, files) in remove {
        let dir = objects.open_dir_nofollow(name)?;
        for (file, data) in files {
            if read(&dir, file, MAX_FILE)? != data {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            dir.remove_file(file)?;
        }
        sync_directory(&dir)?;
        drop(dir);
        objects.remove_dir(name)?;
    }
    sync_directory(&objects)
}

fn selectors(files: &Entries<'_>, path: &str) -> io::Result<Vec<Oid>> {
    let mut roots = vec![history::validate_controls(files, path)?];
    let refs = format!("{path}/{}", history::MIGRATION_REFS);
    for (name, data) in files {
        if name.starts_with(&refs) {
            roots.push(history::parse_ref(
                data.ok_or_else(|| invalid("Invalid plugin history selector"))?,
            )?);
        }
    }
    Ok(roots)
}

impl Records {
    pub(super) fn normalize_histories(
        &mut self,
        marker: &Dir,
        marker_path: &Path,
    ) -> io::Result<()> {
        let mut normalized = Vec::new();
        let files: Entries = self
            .0
            .iter()
            .map(|e| (e.path.as_str(), e.bytes.as_deref()))
            .collect();
        let mut remaining = MAX_INFLATED;
        let mut budget = EntryBudget::new();
        let mut workspace = None;
        for (&path, _) in files
            .iter()
            .filter(|(p, _)| p.ends_with("/.situate/history.git"))
        {
            let scope = match path.split('/').nth(2) {
                Some("config" | "data") => history::Scope::Text,
                Some("drafts") => history::Scope::Draft,
                _ => history::Scope::Source,
            };
            let roots = selectors(&files, path)?;
            let binding = format!("{path}/{SHARED}");
            let local;
            let repo = if files.contains_key(binding.as_str()) {
                if workspace.is_none() {
                    workspace = Some(workspace_repo(marker, marker_path)?);
                }
                workspace.as_ref().unwrap()
            } else {
                let mut limit = remaining;
                (local, _) = history::validate(&files, path, scope, None, &mut limit)?;
                &local
            };
            let mut fanout = HashSet::new();
            git::revisions::walk(repo, roots, &mut remaining, |id, kind, body| {
                git::revisions::append_object(
                    &mut normalized,
                    &mut budget,
                    &mut fanout,
                    path,
                    id,
                    kind,
                    body,
                )
            })?;
        }
        self.0.retain_mut(|entry| {
            let Some((_, name)) = entry.path.split_once("/.situate/history.git/") else {
                return true;
            };
            match name {
                "HEAD" | "refs" | "refs/heads" | "refs/heads/main" | "objects" => true,
                "config" => {
                    entry.bytes = Some(history::CONFIG.to_vec());
                    true
                }
                _ => name.starts_with("refs/situate"),
            }
        });
        self.0.extend(normalized);
        Ok(())
    }
}
