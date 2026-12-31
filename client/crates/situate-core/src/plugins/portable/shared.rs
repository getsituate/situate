use super::*;
use crate::{content::git_storage, durable_storage::open_workspace_marker};
use git2::{Oid, Repository};

// This local marker is never a portable record. In particular an empty or
// incomplete incoming objects/ directory cannot borrow a matching workspace ID.
pub(super) const SHARED: &str = "workspace-objects";

pub(super) fn workspace_marker(history: &Path) -> Option<&Path> {
    let owner = history.parent()?.parent()?;
    let package = if owner.parent()?.ends_with(".situate/plugins") {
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

pub(super) fn workspace_repo(marker: &Dir, path: &Path) -> io::Result<Repository> {
    let directory = marker.open_dir_nofollow("history.git")?;
    let objects = directory.open_dir_nofollow("objects")?;
    if !matches!(directory.symlink_metadata("commondir"),Err(e) if e.kind()==io::ErrorKind::NotFound)
    {
        return Err(invalid("Unexpected workspace history location"));
    }
    if let Some(info) = optional_child(&objects, "info").map_err(io::Error::other)? {
        for entry in info.entries()? {
            if !crate::ignored_files::git_artifact(&entry?)? {
                return Err(invalid("Unsupported Git object location"));
            }
        }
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

pub(super) fn ensure_workspace(root: &Path, marker: &Dir) -> io::Result<()> {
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
/// workspace object database must already exist. Retry only after restoring the backup.
pub fn migrate_workspace_history(root: &Path) -> io::Result<()> {
    import(&open_workspace_marker(root)?, &root.join(".situate"), true)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn import_workspace_sources(marker: &Dir, path: &Path) -> io::Result<()> {
    import(marker, path, false)
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Migration,
    Detached,
    Selected(&'a Entries<'a>),
}

fn import(marker: &Dir, path: &Path, migration: bool) -> io::Result<()> {
    let direct = area::current(marker)?;
    let history = marker.open_dir_nofollow("history.git")?;
    crate::content::reject_links(&history).map_err(io::Error::other)?;
    let repo = workspace_repo(marker, path)?;
    if let Some(packages) = optional_child(marker, "plugins").map_err(io::Error::other)? {
        for id in directory_names(&packages, valid_id).map_err(io::Error::other)? {
            import_package(
                &packages.open_dir_nofollow(&id)?,
                &id,
                &repo,
                &history,
                if migration {
                    Input::Migration
                } else {
                    Input::Detached
                },
                direct,
            )?;
        }
    }
    if migration
        && direct
        && let Some(recovery) =
            optional_child(marker, "plugin-source-recovery").map_err(io::Error::other)?
    {
        for entry in recovery.entries()? {
            let entry = entry?;
            if crate::ignored_files::local_artifact(&entry)? {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("Invalid recovery slot"))?;
            let (id, _) = name
                .len()
                .checked_sub(37)
                .and_then(|at| name.split_at_checked(at))
                .filter(|(id, suffix)| {
                    valid_id(id) && suffix.strip_prefix('-').is_some_and(canonical_uuid)
                })
                .ok_or_else(|| invalid("Invalid recovery slot"))?;
            import_package(
                &recovery.open_dir_nofollow(&name)?,
                id,
                &repo,
                &history,
                Input::Migration,
                true,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn import_staged_package(
    root: &Path,
    marker: &Dir,
    packages: &Dir,
    id: &str,
    selected: Option<&Records>,
) -> io::Result<()> {
    ensure_workspace(root, marker)?;
    if let Some(history) = optional_child(marker, "history.git").map_err(io::Error::other)? {
        crate::content::reject_links(&history).map_err(io::Error::other)?;
        let repo = workspace_repo(marker, &root.join(".situate"))?;
        let entries = selected.map(|records| records.package_entries(id));
        import_package(
            &packages.open_dir_nofollow(id)?,
            id,
            &repo,
            &history,
            entries.as_ref().map_or(Input::Detached, Input::Selected),
            area::current(marker)?,
        )?;
    }
    Ok(())
}

fn import_package(
    package: &Dir,
    id: &str,
    workspace: &Repository,
    history_dir: &Dir,
    input: Input<'_>,
    direct: bool,
) -> io::Result<()> {
    let import = |dir: &Dir, owner: &str, scope| {
        let Some(marker) = optional_child(dir, ".situate").map_err(io::Error::other)? else {
            return Ok(());
        };
        let path = format!("plugins/{owner}/.situate/history.git");
        import_history(&marker, &path, scope, workspace, history_dir, input, direct)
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
    marker: &Dir,
    path: &str,
    scope: history::Scope,
    workspace: &Repository,
    history_dir: &Dir,
    input: Input<'_>,
    direct: bool,
) -> io::Result<()> {
    if let Input::Selected(files) = input {
        if !direct {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let roots = selectors(files, path)?;
        store_incoming(workspace, files, path, scope, &roots)?;
        git_storage::sync_loose_objects(history_dir).map_err(io::Error::other)?;
        return area::install(marker, workspace, history_dir, path, files, roots[0], false);
    }
    let migration = matches!(input, Input::Migration);
    let source = marker.open_dir_nofollow("history.git")?;
    let bound = is_shared(&source)?;
    if bound && !migration {
        return Err(invalid("Unexpected incoming history binding"));
    }
    let intent = crate::content::WRITE_INTENT;
    let interrupted = migration && source.try_exists(intent)?;
    if interrupted {
        crate::durable_storage::rename_noreplace(&source, intent, marker, intent)?;
    }
    let mut entries = Vec::new();
    scan(
        &source,
        path,
        &mut entries,
        &mut (!migration).then(EntryBudget::new),
        &mut HashSet::new(),
        false,
    )?;
    let files: Entries = entries
        .iter()
        .map(|e| (e.path.as_str(), e.bytes.as_deref()))
        .collect();
    let roots = selectors(&files, path)?;
    let remove = if migration {
        let objects = copy_loose(&source, workspace, scope, bound)?;
        validate_local(
            marker,
            workspace,
            &files,
            path,
            scope,
            (!bound).then_some(&objects),
            &roots,
        )?;
        objects
    } else {
        store_incoming(workspace, &files, path, scope, &roots)?;
        let prefix = format!("{path}/objects/");
        let mut objects = BTreeMap::new();
        for (&name, &data) in &files {
            let Some((name, data)) = name.strip_prefix(&prefix).zip(data) else {
                continue;
            };
            let id = Oid::from_str(&name.replace('/', "")).map_err(io::Error::other)?;
            objects.insert(id, history::digest(data)?);
        }
        objects
    };
    // Durable switch before cleanup: a retry can verify the remaining loose
    // objects against the complete shared copy even after partial removal.
    if !bound {
        git_storage::sync_loose_objects(history_dir).map_err(io::Error::other)?;
        if !direct {
            mark_shared(&source)?;
        }
    }
    let objects = source.open_dir_nofollow("objects")?;
    let mut remove = remove.into_iter().peekable();
    while let Some((first, _)) = remove.peek() {
        let prefix = first.as_bytes()[0];
        let name = format!("{prefix:02x}");
        let dir = objects.open_dir_nofollow(&name)?;
        while let Some((id, digest)) = remove.next_if(|(id, _)| id.as_bytes()[0] == prefix) {
            let file = &id.to_string()[2..];
            if history::digest(&read(&dir, file, MAX_FILE)?)? != digest {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            dir.remove_file(file)?;
        }
        sync_directory(&dir)?;
        drop(dir);
        objects.remove_dir(name)?;
    }
    sync_directory(&objects)?;
    if direct {
        drop(objects);
        drop(source);
        area::install(marker, workspace, history_dir, path, &files, roots[0], true)?;
    } else if interrupted {
        crate::durable_storage::rename_noreplace(marker, intent, &source, intent)?;
    }
    if interrupted {
        area::seal_interruption(marker, workspace, path, scope)?;
    }
    Ok(())
}

fn store_incoming(
    workspace: &Repository,
    files: &Entries<'_>,
    path: &str,
    scope: history::Scope,
    roots: &[Oid],
) -> io::Result<()> {
    // A missing object must not be supplied by an unrelated local history.
    let mut limit = MAX_INFLATED;
    let (repo, _) = history::validate(files, path, scope, None, &mut limit)?;
    let mut remaining = MAX_INFLATED;
    git::revisions::walk(
        &repo,
        roots.to_vec(),
        Some(&mut remaining),
        |id, kind, data| store_verified(workspace, id, kind, data, false),
    )
}

fn store_verified(
    repo: &Repository,
    id: Oid,
    kind: git2::ObjectType,
    data: &[u8],
    bound: bool,
) -> io::Result<()> {
    if !bound && git_storage::write_object(repo, kind, data).map_err(io::Error::other)? != id {
        return Err(invalid("Unexpected plugin object"));
    }
    let odb = repo.odb().map_err(io::Error::other)?;
    if odb.read_header(id).map_err(io::Error::other)? != (data.len(), kind) {
        return Err(invalid("Unexpected plugin object"));
    }
    let stored = odb.read(id).map_err(io::Error::other)?;
    if stored.kind() != kind || stored.data() != data {
        return Err(invalid("Workspace object does not match plugin history"));
    }
    Ok(())
}

// Keep only object IDs and fingerprints for the compare-before-remove pass.
// Interrupted writes can leave valid loose objects outside the selected closure.
fn copy_loose(
    source: &Dir,
    destination: &Repository,
    scope: history::Scope,
    bound: bool,
) -> io::Result<BTreeMap<Oid, Oid>> {
    let objects = source.open_dir_nofollow("objects")?;
    let mut copied = BTreeMap::new();
    let mut inflated = Vec::new();
    let bad_name = || invalid("Invalid plugin object name");
    for entry in objects.entries()? {
        let entry = entry?;
        if crate::ignored_files::git_artifact(&entry)? {
            continue;
        }
        let prefix = entry.file_name().into_string().map_err(|_| bad_name())?;
        if !history::entry(&["objects", &prefix], true) {
            return Err(bad_name());
        }
        let dir = objects.open_dir_nofollow(&prefix)?;
        for entry in dir.entries()? {
            let entry = entry?;
            if crate::ignored_files::git_artifact(&entry)? {
                continue;
            }
            let name = entry.file_name().into_string().map_err(|_| bad_name())?;
            if !history::entry(&["objects", &prefix, &name], false) {
                return Err(bad_name());
            }
            let bytes = read(&dir, &name, MAX_FILE)?;
            inflated.resize(history::MAX_INFLATED_OBJECT + 1, 0);
            let mut limit = history::MAX_INFLATED_OBJECT;
            let (id, kind, data) = history::decode_object(
                &format!("{prefix}{name}"),
                &bytes,
                scope,
                &mut inflated,
                &mut limit,
            )?;
            store_verified(destination, id, kind, data, bound)?;
            copied.insert(id, history::digest(&bytes)?);
        }
    }
    Ok(copied)
}

fn validate_local(
    marker: &Dir,
    repo: &Repository,
    files: &Entries<'_>,
    path: &str,
    scope: history::Scope,
    loose: Option<&BTreeMap<Oid, Oid>>,
    roots: &[Oid],
) -> io::Result<usize> {
    let head = roots[0];
    let mut verified = 0;
    git::revisions::walk(repo, roots.to_vec(), None, |id, kind, data| {
        if loose.is_some_and(|objects| !objects.contains_key(&id)) {
            return Err(invalid("Missing plugin object"));
        }
        verified += 1;
        scope.validate_object(kind, data)
    })?;
    history::validate_graph(repo, roots.iter().copied(), scope, None)?;
    history::validate_selectors(repo, files, path, scope, head)?;
    crate::content::git_snapshot::verify_plugin_retained_deletes(repo, head, marker)
        .map_err(|_| invalid("Invalid plugin history"))?;
    Ok(verified)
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

pub(crate) fn write_checkpoint(root: &Path, stage: &Repository) -> io::Result<(Oid, Vec<Oid>)> {
    let root = std::path::absolute(root)?;
    let marker = open_workspace_marker(&root)?;
    let scan = || {
        let (mut records, deleted) = Records::scan_workspace(&marker, false, Projection::Local)?;
        let mut bindings = HashSet::new();
        records.0.retain(|entry| {
            if let Some((path, SHARED)) = entry.path.rsplit_once('/')
                && path.ends_with("/.situate/history.git")
            {
                bindings.insert(path.to_owned());
                return false;
            }
            true
        });
        Ok::<_, io::Error>((records, bindings, deleted))
    };
    let (records, bindings, deleted) = scan()?;
    let mut unverified = deleted.clone();
    let files = records.checked_entries(Projection::Local)?;
    validate_metadata(&files)?;
    let mut workspace = None;
    let mut parents = BTreeSet::new();
    let tree = git::write_tree(stage, &files, |path, scope| {
        let owner = path
            .strip_suffix("/history.git")
            .ok_or_else(|| invalid("Invalid plugin history"))?;
        let dir = owner
            .split('/')
            .try_fold(marker.try_clone()?, |dir, name| dir.open_dir_nofollow(name))?;
        let bound = bindings.contains(path);
        let source = optional_child(&dir, "history.git").map_err(io::Error::other)?;
        if let Some(source) = &source {
            if is_shared(source)? != bound {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        } else if !bound || area::anchor(&dir)?.is_none() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let repo = if bound {
            if workspace.is_none() {
                workspace = Some(workspace_repo(&marker, &root.join(".situate"))?);
            }
            workspace.as_ref().unwrap()
        } else {
            stage
        };
        let roots = selectors(&files, path)?;
        let objects = source
            .as_ref()
            .map(|source| copy_loose(source, repo, scope, bound))
            .transpose()?
            .unwrap_or_default();
        let verified = validate_local(
            &dir,
            repo,
            &files,
            path,
            scope,
            (!bound).then_some(&objects),
            &roots,
        )?;
        if !bound && verified != objects.len() {
            return Err(invalid("Unexpected plugin objects"));
        }
        if scope == history::Scope::Source {
            let id = path
                .split('/')
                .nth(1)
                .ok_or_else(|| invalid("Invalid plugin owner"))?;
            if unverified.remove(id) {
                identity(&files, &format!("plugins/{id}/.runtime"))?;
            }
        }
        parents.extend(roots.iter().copied());
        Ok(roots[0])
    })?;
    if !unverified.is_empty() {
        return Err(invalid("Missing history for retained plugin deletion"));
    }
    if scan()? != (records, bindings, deleted) {
        return Err(io::Error::other("Plugin records changed during capture"));
    }
    Ok((tree, parents.into_iter().collect()))
}

impl Records {
    pub(super) fn normalize_histories(
        &mut self,
        marker: &Dir,
        marker_path: &Path,
        mut track: impl FnMut(Oid),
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
            let scope = history::Scope::for_history(path);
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
            git::revisions::walk(repo, roots, Some(&mut remaining), |id, kind, body| {
                track(id);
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
