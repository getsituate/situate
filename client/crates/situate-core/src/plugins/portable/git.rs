use super::*;
use git2::{ObjectType, Oid, Repository};

pub(super) mod revisions;

const DIR: i32 = 0o040000;
const FILE: i32 = 0o100644;

pub(super) fn project(repo: &Repository, files: &Entries<'_>) -> io::Result<Oid> {
    write_tree(repo, files, |path, _| {
        history::validate_controls(files, path)
    })
}

pub(super) fn package(repo: &Repository, root: Oid, id: &str) -> io::Result<Option<Oid>> {
    let tree = repo.find_tree(root).map_err(io::Error::other)?;
    match tree.get_path(format!("packages/{id}").as_ref()) {
        Ok(entry) => Ok(Some(entry.id())),
        Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(e) => Err(io::Error::other(e)),
    }
}

// Keep each area with its selected revision. A workspace merge can join
// two histories without inventing a new source revision.
pub(super) fn merge_package<'a>(
    repo: &Repository,
    id: &str,
    [base, left, right]: [Oid; 3],
    local: &[&'a Entry],
    incoming: &[&'a Entry],
) -> io::Result<Option<Vec<&'a Entry>>> {
    let ancestor = &repo.find_tree(base).map_err(io::Error::other)?;
    let ours = &repo.find_tree(left).map_err(io::Error::other)?;
    let theirs = &repo.find_tree(right).map_err(io::Error::other)?;
    let at = |tree: &git2::Tree<'_>, path: &str| match tree.get_path(path.as_ref()) {
        Ok(entry) => Ok(Some(entry.id())),
        Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(e) => Err(io::Error::other(e)),
    };
    let identity = at(ancestor, "metadata/identity")?;
    if identity.is_none()
        || identity != at(ours, "metadata/identity")?
        || identity != at(theirs, "metadata/identity")?
    {
        return Ok(None);
    }
    let mut take = Vec::new();
    for (area, history) in [
        ("code", Some("history/source")),
        ("config", Some("history/config")),
        ("data", Some("history/data")),
        ("drafts", None),
        ("metadata", None),
    ] {
        let pair = |tree: &git2::Tree<'_>| {
            let selector = history.map(|path| at(tree, path)).transpose()?.flatten();
            Ok::<_, io::Error>((at(tree, area)?, selector))
        };
        let old = pair(ancestor)?;
        let here = pair(ours)?;
        let there = pair(theirs)?;
        if there != old && there != here {
            if here != old || there.0.is_none() {
                return Ok(None);
            }
            match area {
                "code" => take.extend(["code", ".situate"]),
                "metadata" => take.push(".runtime"),
                _ => take.push(area),
            }
        }
    }
    let use_peer = |e: &&Entry| {
        e.path
            .split('/')
            .nth(2)
            .is_some_and(|area| take.contains(&area))
    };
    let mut candidate: Vec<_> = local
        .iter()
        .copied()
        .filter(|e| !use_peer(e))
        .chain(incoming.iter().copied().filter(use_peer))
        .collect();
    candidate.sort_unstable_by_key(|e| &e.path);

    // An index omits empty directories. Never accept a merge that silently
    // drops one, combines divergent revisions or changes other package state.
    let mut options = git2::MergeOptions::new();
    options.find_renames(false);
    let mut index = repo
        .merge_trees(ancestor, ours, theirs, Some(&options))
        .map_err(io::Error::other)?;
    let expected = project(repo, &super::conflict::package_entries(&candidate))?;
    if index.has_conflicts()
        || package(repo, expected, id)?
            != Some(index.write_tree_to(repo).map_err(io::Error::other)?)
    {
        return Ok(None);
    }
    Ok(Some(candidate))
}

fn malformed() -> io::Error {
    invalid("Invalid portable plugin tree")
}

#[derive(Default)]
struct Directory {
    dirs: BTreeMap<String, Directory>,
    files: BTreeMap<String, (Oid, i32)>,
}

impl Directory {
    fn at(&mut self, path: &str) -> &mut Self {
        path.split('/')
            .fold(self, |dir, name| dir.dirs.entry(name.into()).or_default())
    }

    fn write(self, repo: &Repository) -> io::Result<Oid> {
        let mut builder = repo.treebuilder(None).map_err(io::Error::other)?;
        for (name, dir) in self.dirs {
            if self.files.contains_key(&name) {
                return Err(malformed());
            }
            builder
                .insert(name, dir.write(repo)?, DIR)
                .map_err(io::Error::other)?;
        }
        for (name, (id, mode)) in self.files {
            builder.insert(name, id, mode).map_err(io::Error::other)?;
        }
        builder.write().map_err(io::Error::other)
    }
}

impl Records {
    // This is only a traversal hint. The complete owner tree and the source
    // parents are verified together before returning any historical content.
    pub(crate) fn source_roots(
        repo: &Repository,
        tree: Oid,
        plugin: &str,
        incarnation: &str,
    ) -> io::Result<Option<(Oid, Vec<Oid>)>> {
        let tree = repo.find_tree(tree).map_err(|_| malformed())?;
        let entry = |suffix: &str| {
            let path = format!("packages/{plugin}/{suffix}");
            match tree.get_path(Path::new(&path)) {
                Ok(entry) if entry.filemode_raw() == FILE => Ok(Some(entry.id())),
                Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
                _ => Err(malformed()),
            }
        };
        let Some(identity) = entry("metadata/identity")? else {
            return Ok(None);
        };
        if object(repo, identity, ObjectType::Blob, 36)? != incarnation.as_bytes() {
            return Ok(None);
        }
        entry("history/source/source.json")?
            .map(|id| revisions::source_roots(repo, id))
            .transpose()
    }

    pub(crate) fn write_git_tree(&self, repo: &Repository) -> io::Result<Oid> {
        self.validate()?;
        let mut files = Entries::new();
        for entry in &self.0 {
            if classify(&entry.path, entry.bytes.is_none())? != Kind::Portable {
                return Err(malformed());
            }
            files.insert(entry.path.as_str(), entry.bytes.as_deref());
        }
        let mut remaining = MAX_INFLATED;
        write_tree(repo, &files, |path, scope| {
            revisions::write(repo, &files, path, scope, &mut remaining)
        })
    }
}

pub(super) fn write_tree(
    repo: &Repository,
    files: &Entries<'_>,
    mut history_head: impl FnMut(&str, history::Scope) -> io::Result<Oid>,
) -> io::Result<Oid> {
    let mut root = Directory::default();
    for (&path, &bytes) in files {
        let mut parts: Vec<_> = path.split('/').collect();
        parts[0] = "packages";
        if let Some((owner, suffix)) = path.split_once("/.situate/") {
            let owners: Vec<_> = owner.split('/').collect();
            let (scope, area) = match owners.as_slice() {
                [_, _] => (history::Scope::Source, "source"),
                [_, _, area @ ("data" | "config")] => (history::Scope::Text, *area),
                [_, _, "drafts", uuid] => (history::Scope::Draft, *uuid),
                _ => return Err(malformed()),
            };
            if suffix == "history.git" {
                let dir = root.at(&format!("packages/{}/history/{area}", parts[1]));
                let head = history_head(path, scope)?;
                revisions::write_manifest(repo, dir, files, path, head)?;
            } else if suffix == "plugin-draft.json" {
                let data = bytes.ok_or_else(malformed)?;
                root.at(&format!("packages/{}/drafts/{area}", parts[1]))
                    .files
                    .insert(
                        "draft.json".into(),
                        (repo.blob(data).map_err(io::Error::other)?, FILE),
                    );
            }
            continue;
        }
        if path.ends_with("/.situate") {
            continue;
        }
        if parts.get(2) == Some(&".runtime") {
            parts[2] = "metadata";
        }
        if parts
            .iter()
            .any(|name| name.eq_ignore_ascii_case("history.git"))
        {
            return Err(malformed());
        }
        if let Some(data) = bytes {
            let name = parts.pop().ok_or_else(malformed)?;
            root.at(&parts.join("/")).files.insert(
                name.into(),
                (repo.blob(data).map_err(io::Error::other)?, FILE),
            );
        } else {
            root.at(&parts.join("/"));
        }
    }
    root.write(repo)
}

impl Records {
    pub(super) fn replace_code(
        &mut self,
        repo: &Repository,
        revision: &str,
        prefix: &str,
    ) -> io::Result<()> {
        if !sources::valid_revision(revision) {
            return Err(malformed());
        }
        let id = Oid::from_str(revision).map_err(|_| malformed())?;
        let tree = repo.find_commit(id).map_err(|_| malformed())?.tree_id();
        self.0.retain(|entry| !entry.path.starts_with(prefix));
        let mut decoder = Decoder {
            repo,
            entries: Vec::new(),
            budget: Some(EntryBudget::new()),
            parents: BTreeSet::new(),
            inflated: 0,
            source: None,
            view: None,
        };
        decoder.walk(tree, prefix.trim_end_matches('/'))?;
        if decoder.entries.len() > MAX_FILES {
            return Err(malformed());
        }
        self.0.extend(decoder.entries);
        self.0.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }

    pub(crate) fn read_git_tree(repo: &Repository, tree: Oid) -> io::Result<(Self, Vec<Oid>)> {
        let (records, parents, _) = Self::decode(repo, tree, None, Projection::Transport)?;
        Ok((records, parents))
    }

    pub(crate) fn read_source_view(
        repo: &Repository,
        tree: Oid,
        parents: &[Oid],
        plugin: &str,
        projection: Projection,
    ) -> io::Result<(Self, tempfile::TempDir)> {
        let (records, expected, view) =
            Self::decode(repo, tree, Some(format!("plugins/{plugin}")), projection)?;
        if parents != expected {
            return Err(malformed());
        }
        let view = view.ok_or_else(malformed)?;
        std::fs::create_dir(view.path().join("code"))?;
        std::fs::create_dir(view.path().join(".situate/drafts"))?;
        std::fs::File::create_new(view.path().join(".situate/content.lock"))?;
        Ok((records, view))
    }

    fn decode(
        repo: &Repository,
        tree: Oid,
        source: Option<String>,
        projection: Projection,
    ) -> io::Result<(Self, Vec<Oid>, Option<tempfile::TempDir>)> {
        let mut decoder = Decoder {
            source,
            view: None,
            repo,
            entries: Vec::new(),
            parents: BTreeSet::new(),
            budget: projection.budget(),
            inflated: MAX_INFLATED,
        };
        decoder.walk(tree, "")?;
        decoder.entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let records = Self(decoder.entries);
        if projection == Projection::Transport {
            records.validate()?;
        } else {
            validate_metadata(&records.checked_entries(projection)?)?;
        }
        Ok((records, decoder.parents.into_iter().collect(), decoder.view))
    }
}

struct Decoder<'a> {
    repo: &'a Repository,
    entries: Vec<Entry>,
    parents: BTreeSet<Oid>,
    source: Option<String>,
    view: Option<tempfile::TempDir>,
    budget: Option<EntryBudget>,
    inflated: usize,
}

impl Decoder<'_> {
    fn add(&mut self, path: String, bytes: Option<Vec<u8>>) -> io::Result<()> {
        if let Some(budget) = &mut self.budget {
            budget.reserve(self.entries.len(), &path, bytes.is_none())?;
        }
        if classify(&path, bytes.is_none())? != Kind::Portable {
            return Err(malformed());
        }
        if let Some(data) = &bytes {
            if data.len() as u64 > MAX_FILE {
                return Err(malformed());
            }
            if let Some(budget) = &mut self.budget {
                budget.charge(data.len())?;
            }
        }
        self.entries.push(Entry { path, bytes });
        Ok(())
    }

    fn walk(&mut self, tree: Oid, parent: &str) -> io::Result<()> {
        let entries = checked_tree(self.repo, tree, false)?;
        for entry in &entries {
            let name = entry.name().map_err(|_| malformed())?;
            let directory = entry.filemode_raw() == DIR;
            let path = match parent.split('/').collect::<Vec<_>>().as_slice() {
                [""] if name == "packages" && directory => "plugins".to_owned(),
                [""] => return Err(malformed()),
                ["plugins", _] if name == "metadata" && directory => format!("{parent}/.runtime"),
                ["plugins", _] if name == "history" && directory => {
                    self.histories(entry.id(), parent)?;
                    continue;
                }
                ["plugins", _, "drafts", _] if name == "draft.json" && !directory => {
                    format!("{parent}/.situate/plugin-draft.json")
                }
                _ if name == ".runtime" && parent.split('/').count() == 2 => {
                    return Err(malformed());
                }
                _ => format!("{parent}/{name}"),
            };
            if directory {
                self.add(path.clone(), None)?;
                self.walk(entry.id(), &path)?;
            } else {
                let data = object(
                    self.repo,
                    entry.id(),
                    ObjectType::Blob,
                    self.budget.as_ref().map_or(MAX_FILE as usize, |budget| {
                        budget.bytes.min(MAX_FILE as usize)
                    }),
                )?;
                self.add(path, Some(data))?;
            }
        }
        Ok(())
    }

    fn histories(&mut self, tree: Oid, package: &str) -> io::Result<()> {
        let histories = checked_tree(self.repo, tree, false)?;
        if histories.is_empty() {
            return Err(malformed());
        }
        for entry in &histories {
            let area = entry.name().map_err(|_| malformed())?;
            let marker = match area {
                "source" => format!("{package}/.situate"),
                "config" | "data" => format!("{package}/{area}/.situate"),
                id if canonical_uuid(id) => format!("{package}/drafts/{id}/.situate"),
                _ => return Err(malformed()),
            };
            if entry.filemode_raw() != DIR {
                return Err(malformed());
            }
            self.add(marker.clone(), None)?;
            self.add(format!("{marker}/drafts"), None)?;
            self.restore_history(entry.id(), &format!("{marker}/history.git"))?;
        }
        Ok(())
    }
}

fn object(repo: &Repository, id: Oid, kind: ObjectType, limit: usize) -> io::Result<Vec<u8>> {
    let odb = repo.odb().map_err(io::Error::other)?;
    let (size, actual) = odb.read_header(id).map_err(|_| malformed())?;
    if actual != kind || size > limit {
        return Err(malformed());
    }
    let item = odb.read(id).map_err(|_| malformed())?;
    if item.kind() != kind
        || item.data().len() != size
        || Oid::hash_object(kind, item.data()).map_err(io::Error::other)? != id
    {
        return Err(malformed());
    }
    Ok(item.data().to_vec())
}

fn checked_tree(repo: &Repository, id: Oid, historical: bool) -> io::Result<git2::Tree<'_>> {
    let bytes = object(repo, id, ObjectType::Tree, MAX_FILE as usize)?;
    let tree = repo.find_tree(id).map_err(|_| malformed())?;
    if tree.len() > MAX_ENTRIES {
        return Err(malformed());
    }
    let mut previous = Vec::new();
    let mut canonical = Vec::with_capacity(bytes.len());
    let mut names = HashSet::new();
    for entry in &tree {
        let name = entry.name().map_err(|_| malformed())?;
        let mode = entry.filemode_raw();
        let mut key = name.as_bytes().to_vec();
        key.push(if mode == DIR { b'/' } else { 0 });
        if !(matches!(mode, DIR | FILE) || historical && mode == 0o100755)
            || name.contains('/')
            || !(portable_path(name) || historical && name == ".situate" && mode == DIR)
            || name.eq_ignore_ascii_case("history.git")
            || previous >= key
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err(malformed());
        }
        previous = key;
        write!(canonical, "{mode:o} {name}\0")?;
        canonical.extend_from_slice(entry.id().as_bytes());
    }
    if canonical != bytes {
        return Err(malformed());
    }
    Ok(tree)
}
