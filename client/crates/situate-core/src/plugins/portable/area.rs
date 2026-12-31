use super::*;
use crate::content::git_storage::{self, History};
use git2::{Oid, Repository};

pub(crate) const REFS: &str = "refs/situate/plugins";

pub(crate) fn is_anchor(name: &str) -> bool {
    name.strip_prefix("area-").is_some_and(canonical_uuid)
}

pub(crate) fn anchor(marker: &Dir) -> io::Result<Option<String>> {
    let mut found = None;
    for entry in marker.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| is_anchor(name)) else {
            continue;
        };
        if !entry.file_type()?.is_file() || entry.metadata()?.len() != 0 || found.is_some() {
            return Err(invalid("Invalid plugin area"));
        }
        found = Some(name.to_owned());
    }
    Ok(found)
}

pub(crate) fn require(marker: &Dir) -> io::Result<()> {
    if anchor(marker)?.is_some() {
        if marker.try_exists("history.git")? || marker.try_exists("content.lock")? {
            return Err(invalid("Ambiguous plugin history"));
        }
    } else {
        marker.open_dir_nofollow("history.git")?;
    }
    Ok(())
}

// The empty ownership file moves with the directory on an atomic package swap.
// A staged generation must never advance a ref held by the previous generation.
fn new_anchor() -> String {
    format!("area-{}", uuid::Uuid::new_v4())
}

fn branch(owner: &str, name: &str) -> io::Result<String> {
    let id = history::digest(format!("{owner}/{name}").as_bytes())?;
    Ok(format!("{REFS}/{id}"))
}

pub(crate) fn current(marker: &Dir) -> io::Result<bool> {
    let file = situate_migrations::WORKSPACE_METADATA_FILE;
    if !marker.try_exists(file)? {
        return Ok(false);
    }
    let metadata: serde_json::Value = serde_json::from_slice(&read(
        marker,
        file,
        situate_migrations::WORKSPACE_METADATA_LIMIT,
    )?)
    .map_err(io::Error::other)?;
    Ok(metadata["minimumReaderEpoch"]
        .as_u64()
        .is_some_and(|epoch| epoch >= 5))
}

pub(crate) struct Area {
    pub lock: String,
    pub history: History,
    pub directory: Dir,
    pub fresh: bool,
}

pub(crate) fn open(path: &Path, marker: &Dir, create: bool) -> io::Result<Option<Area>> {
    let Some(base) = shared::workspace_marker(path) else {
        return Ok(None);
    };
    let root = base.parent().ok_or_else(|| invalid("Missing workspace"))?;
    let managed = crate::durable_storage::open_workspace_marker(root)?;
    let existing = anchor(marker)?;
    if !current(&managed)? {
        if existing.is_some() {
            return Err(invalid("Plugin area requires workspace history"));
        }
        return Ok(None);
    }
    let fresh = existing.is_none();
    if marker.try_exists("history.git")?
        || marker.try_exists("content.lock")?
        || (fresh && (!create || marker.try_exists("drafts")?))
    {
        return Err(invalid("Missing or ambiguous plugin history"));
    }
    if fresh {
        shared::ensure_workspace(root, &managed)?;
    }
    let directory = managed.open_dir_nofollow("history.git")?;
    crate::content::reject_links(&directory.open_dir_nofollow("refs")?)
        .map_err(io::Error::other)?;
    let repo = shared::workspace_repo(&managed, base)?;
    let owner = path
        .parent()
        .and_then(Path::parent)
        .and_then(|path| path.strip_prefix(base).ok())
        .and_then(Path::to_str)
        .ok_or_else(|| invalid("Invalid plugin owner"))?
        .replace('\\', "/");
    let lock = existing.unwrap_or_else(new_anchor);
    let branch = branch(&owner, &lock)?;
    let history = History::area(repo, branch);
    if !fresh {
        history
            .current()
            .and_then(|r| Ok(r.peel_to_commit()?.tree()?))
            .map_err(io::Error::other)?;
    }
    Ok(Some(Area {
        lock,
        history,
        directory,
        fresh,
    }))
}

pub(crate) fn repository(path: &Path) -> io::Result<History> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Invalid plugin history path"))?;
    let marker = Dir::open_ambient_dir(parent, ambient_authority())?;
    if let Some(area) = open(path, &marker, false)? {
        return Ok(area.history);
    }
    let repo = Repository::open_bare(path).map_err(io::Error::other)?;
    shared::bind_source_history(&repo, path)?;
    Ok(History::ordinary(repo))
}

// The portable codec also reads old checkpoints. Supply its selector records
// from workspace refs without materializing a Git directory in the package.
pub(super) fn project(marker: &Dir, records: &mut Records) -> io::Result<()> {
    let owners: Vec<_> = records
        .0
        .iter()
        .filter_map(|entry| entry.path.strip_suffix("/.situate").map(str::to_owned))
        .collect();
    if owners.is_empty() {
        return Ok(());
    }
    let refs = marker
        .open_dir_nofollow("history.git")?
        .open_dir_nofollow("refs")?
        .open_dir_nofollow("situate")?
        .open_dir_nofollow("plugins")?;
    let mut retained = BTreeMap::<String, BTreeMap<String, String>>::new();
    for entry in refs.entries()? {
        let entry = entry?;
        if crate::ignored_files::git_artifact(&entry)? {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("Invalid plugin ref"))?;
        if !valid_ref(&name) || !entry.file_type()?.is_file() {
            return Err(invalid("Invalid plugin ref"));
        }
        if let Some((id, old)) = name.split_once('-') {
            let target = history::parse_ref(&read(&refs, &name, 41)?)?;
            retained
                .entry(id.into())
                .or_default()
                .insert(old.into(), target.to_string());
        }
    }
    for owner in owners {
        let dir = owner
            .split('/')
            .try_fold(marker.try_clone()?, |dir, name| dir.open_dir_nofollow(name))?
            .open_dir_nofollow(".situate")?;
        require(&dir)?;
        let name = anchor(&dir)?.ok_or_else(|| invalid("Missing plugin area"))?;
        let branch = branch(&owner, &name)?;
        let id = branch.rsplit('/').next().unwrap();
        let tip = history::parse_ref(&read(&refs, id, 41)?)?;
        let path = format!("{owner}/.situate/history.git");
        git::revisions::controls(
            &path,
            tip,
            &retained.remove(id).unwrap_or_default(),
            |path, bytes| {
                records.0.push(Entry { path, bytes });
                Ok(())
            },
        )?;
        records.0.push(Entry {
            path: format!("{path}/{}", shared::SHARED),
            bytes: Some(Vec::new()),
        });
    }
    Ok(())
}

pub(super) fn install(
    marker: &Dir,
    repo: &Repository,
    history_dir: &Dir,
    path: &str,
    files: &Entries<'_>,
    tip: Oid,
    retire: bool,
) -> io::Result<()> {
    let owner = path
        .strip_suffix("/.situate/history.git")
        .ok_or_else(|| invalid("Invalid plugin area"))?;
    if anchor(marker)?.is_some() || !read(marker, "content.lock", 0)?.is_empty() {
        return Err(invalid("Invalid plugin ownership"));
    }
    let lock = new_anchor();
    let branch = branch(owner, &lock)?;
    let publish = |name: &str, id| -> io::Result<()> {
        repo.reference(name, id, false, "")
            .map_err(io::Error::other)?;
        if repo.refname_to_id(name).map_err(io::Error::other)? != id {
            return Err(invalid("Invalid workspace plugin ref"));
        }
        Ok(())
    };
    publish(&branch, tip)?;
    let prefix = format!("{path}/{}", history::MIGRATION_REFS);
    for (name, data) in files {
        if let Some(parent) = name.strip_prefix(&prefix) {
            let id = history::parse_ref(data.ok_or_else(|| invalid("Missing retained revision"))?)?;
            publish(&format!("{branch}-{parent}"), id)?;
        }
    }
    git_storage::sync_controls(history_dir).map_err(io::Error::other)?;
    // Only the migration backup or a private incoming stage permits retirement.
    // Unknown files and changes since verification must survive a failed upgrade.
    if retire {
        retire_controls(&marker.open_dir_nofollow("history.git")?, path, files)?;
        marker.remove_dir("history.git")?;
    } else if marker.try_exists("history.git")? {
        return Err(invalid("Unexpected plugin repository"));
    }
    crate::durable_storage::rename_noreplace(marker, "content.lock", marker, &lock)?;
    sync_directory(marker)
}

// Run normal write recovery against the migrated ref, never a package
// occupying the same path as a displaced generation.
pub(super) fn seal_interruption(
    marker: &Dir,
    workspace: &Repository,
    path: &str,
    scope: history::Scope,
) -> io::Result<()> {
    let area = workspace
        .path()
        .parent()
        .and_then(|base| base.join(path).parent().map(Path::to_owned))
        .ok_or_else(|| invalid("Invalid plugin area"))?;
    if same_file::Handle::from_path(&area)?
        != same_file::Handle::from_file(marker.try_clone()?.into_std_file())?
    {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let root = area
        .parent()
        .ok_or_else(|| invalid("Missing plugin contents"))?;
    let content = if scope == history::Scope::Source {
        let code = root.join("code");
        if !code.symlink_metadata()?.is_dir() {
            return Err(invalid("Invalid plugin code directory"));
        }
        code
    } else {
        root.to_owned()
    };
    crate::content::ContentStore::open_with_history(&content, &area).map_err(io::Error::other)?;
    Ok(())
}

fn retire_controls(dir: &Dir, prefix: &str, files: &Entries<'_>) -> io::Result<()> {
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("Invalid history entry"))?;
        let path = format!("{prefix}/{name}");
        let kind = entry.file_type()?;
        if kind.is_dir() {
            retire_controls(&dir.open_dir_nofollow(&name)?, &path, files)?;
            dir.remove_dir(&name)?;
        } else if kind.is_file()
            && (crate::ignored_files::git_artifact(&entry)?
                || files.get(path.as_str()).copied().flatten()
                    == Some(read(dir, &name, MAX_FILE)?.as_slice()))
        {
            dir.remove_file(&name)?;
        } else {
            return Err(io::ErrorKind::WouldBlock.into());
        }
    }
    Ok(())
}

pub(crate) fn valid_ref(name: &str) -> bool {
    let oid =
        |part: &str| part.len() == 40 && Oid::from_str(part).is_ok_and(|id| id.to_string() == part);
    match name.split_once('-') {
        Some((area, revision)) => oid(area) && oid(revision),
        None => oid(name),
    }
}
