use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    tip: String,
    migrations: BTreeMap<String, String>,
}

fn oid(text: &str) -> io::Result<Oid> {
    if text.len() != 40 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(malformed());
    }
    Oid::from_str(text).map_err(|_| malformed())
}

pub(super) fn source_roots(repo: &Repository, id: Oid) -> io::Result<(Oid, Vec<Oid>)> {
    let bytes = object(repo, id, ObjectType::Blob, MAX_FILE as usize)?;
    let source: Manifest = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok((
        oid(&source.tip)?,
        source
            .migrations
            .values()
            .map(|value| oid(value))
            .collect::<io::Result<_>>()?,
    ))
}

fn check_commit(bytes: &[u8]) -> io::Result<Oid> {
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let (headers, message) = text.split_once("\n\n").ok_or_else(malformed)?;
    let summary = message
        .split_once("\n\nSituate-History: ")
        .and_then(|(summary, _)| summary.strip_prefix("native.history."))
        .ok_or_else(malformed)?;
    let mut lines = headers.split('\n');
    let tree = oid(lines
        .next()
        .and_then(|line| line.strip_prefix("tree "))
        .ok_or_else(malformed)?)?;
    let mut author = lines.next().ok_or_else(malformed)?;
    let parent = author.strip_prefix("parent ");
    if let Some(parent) = parent {
        oid(parent)?;
        author = lines.next().ok_or_else(malformed)?;
    }
    let date = author
        .strip_prefix("author Situate <content@situate.invalid> ")
        .ok_or_else(malformed)?;
    let (seconds, zone) = date.split_once(' ').ok_or_else(malformed)?;
    let zone = zone.as_bytes();
    if seconds.parse::<i64>().is_err()
        || zone.len() != 5
        || !matches!(zone[0], b'+' | b'-')
        || !zone[1..].iter().all(u8::is_ascii_digit)
        || &zone[1..3] > b"23".as_slice()
        || &zone[3..5] > b"59".as_slice()
        || lines
            .next()
            .and_then(|line| line.strip_prefix("committer Situate <content@situate.invalid> "))
            != Some(date)
        || summary.is_empty()
        || !summary.bytes().all(|b| b.is_ascii_alphabetic())
        || text.contains('\0')
    {
        return Err(malformed());
    }
    if let Some(header) = lines.next() {
        let path = header
            .strip_prefix("situate-write ")
            .ok_or_else(malformed)?;
        let decoded: String = serde_json::from_str(path).map_err(|_| malformed())?;
        if parent.is_none()
            || lines.next().is_some()
            || !portable_path(&decoded)
            || serde_json::to_string(&decoded).map_err(io::Error::other)? != path
        {
            return Err(malformed());
        }
    }
    Ok(tree)
}

pub(super) fn write(
    repo: &Repository,
    files: &Entries<'_>,
    path: &str,
    scope: history::Scope,
    remaining: &mut usize,
) -> io::Result<Oid> {
    let (validated, head) = history::validate(files, path, scope, None, remaining)?;
    let odb = validated.odb().map_err(io::Error::other)?;
    let prefix = format!("{path}/");
    for (&name, &data) in files {
        let Some((name, _)) = name.strip_prefix(&prefix).zip(data) else {
            continue;
        };
        let Some(object) = name.strip_prefix("objects/") else {
            continue;
        };
        let id = oid(&object.replace('/', ""))?;
        let item = odb.read(id).map_err(io::Error::other)?;
        if item.kind() == ObjectType::Commit {
            check_commit(item.data())?;
        }
        if crate::content::git_storage::write_object(repo, item.kind(), item.data())
            .map_err(io::Error::other)?
            != id
        {
            return Err(malformed());
        }
    }
    Ok(head)
}

pub(super) fn write_manifest(
    repo: &Repository,
    dir: &mut Directory,
    files: &Entries<'_>,
    path: &str,
    head: Oid,
) -> io::Result<()> {
    let mut manifest = Manifest {
        tip: head.to_string(),
        migrations: BTreeMap::new(),
    };
    let prefix = format!("{path}/{}", history::MIGRATION_REFS);
    for (&name, &data) in files {
        if let Some(source) = name.strip_prefix(&prefix) {
            let target = history::parse_ref(data.ok_or_else(malformed)?)?;
            manifest
                .migrations
                .insert(source.into(), target.to_string());
        }
    }
    let bytes = serde_json::to_vec(&manifest).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(malformed());
    }
    dir.files.insert(
        "source.json".into(),
        (repo.blob(&bytes).map_err(io::Error::other)?, FILE),
    );
    Ok(())
}

pub(in crate::plugins::portable) fn controls(
    path: &str,
    tip: Oid,
    migrations: &BTreeMap<String, String>,
    mut add: impl FnMut(String, Option<Vec<u8>>) -> io::Result<()>,
) -> io::Result<()> {
    for name in ["", "/objects", "/refs", "/refs/heads"] {
        add(format!("{path}{name}"), None)?;
    }
    add(format!("{path}/HEAD"), Some(history::HEAD.to_vec()))?;
    add(format!("{path}/config"), Some(history::CONFIG.to_vec()))?;
    add(
        format!("{path}/refs/heads/main"),
        Some(format!("{tip}\n").into_bytes()),
    )?;
    if !migrations.is_empty() {
        for name in [
            "refs/situate",
            "refs/situate/migrations",
            "refs/situate/migrations/plugin-manifests",
        ] {
            add(format!("{path}/{name}"), None)?;
        }
    }

    for (source, target) in migrations {
        add(
            format!("{path}/{}{source}", history::MIGRATION_REFS),
            Some(format!("{target}\n").into_bytes()),
        )?;
    }
    Ok(())
}

impl Decoder<'_> {
    pub(super) fn restore_history(&mut self, tree: Oid, path: &str) -> io::Result<()> {
        let directory = checked_tree(self.repo, tree, false)?;
        let metadata = directory
            .get_name("source.json")
            .filter(|e| directory.len() == 1 && e.filemode_raw() == FILE)
            .ok_or_else(malformed)?
            .id();
        let bytes = object(self.repo, metadata, ObjectType::Blob, MAX_FILE as usize)?;
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
        if serde_json::to_vec(&manifest).map_err(io::Error::other)? != bytes {
            return Err(malformed());
        }
        let tip = oid(&manifest.tip)?;
        let mut roots = vec![tip];
        let start = self.entries.len();
        controls(path, tip, &manifest.migrations, |name, bytes| {
            self.add(name, bytes)
        })?;
        let mut retained = Vec::new();
        for (source, target) in manifest.migrations {
            let source = oid(&source)?;
            let target = oid(&target)?;
            roots.push(target);
            let name = format!("{}{source}", history::MIGRATION_REFS);
            retained.push((name.into_bytes(), target));
        }
        self.parents.extend(&roots);
        // Keep validation and any historical reader confined to this owner's
        // closure. Never expose the workspace ODB to an incoming package.
        let view = self
            .source
            .as_ref()
            .filter(|package| path == format!("{package}/.situate/history.git"))
            .map(|_| tempfile::tempdir())
            .transpose()?;
        let isolated = if let Some(view) = &view {
            let marker = view.path().join(".situate");
            std::fs::create_dir(&marker)?;
            let mut options = git2::RepositoryInitOptions::new();
            options
                .bare(true)
                .external_template(false)
                .initial_head("main");
            Repository::init_opts(marker.join("history.git"), &options).map_err(io::Error::other)?
        } else {
            let odb = git2::Odb::new().map_err(io::Error::other)?;
            odb.add_new_mempack_backend(1).map_err(io::Error::other)?;
            Repository::from_odb(odb).map_err(io::Error::other)?
        };
        let mut objects = 0;
        let odb = isolated.odb().map_err(io::Error::other)?;
        let mut fanout = HashSet::new();
        let limit = self.budget.as_ref().map(|_| &mut self.inflated);
        let scope = history::Scope::for_history(path);
        walk(self.repo, roots.clone(), limit, |id, kind, body| {
            objects += 1;
            if odb.write(kind, body).map_err(io::Error::other)? != id {
                return Err(malformed());
            }
            if let Some(budget) = &mut self.budget {
                append_object(&mut self.entries, budget, &mut fanout, path, id, kind, body)?;
            } else {
                scope.validate_object(kind, body)?;
            }
            Ok(())
        })?;
        if self.budget.is_none() {
            let controls = self.entries[start..]
                .iter()
                .map(|e| (e.path.as_str(), e.bytes.as_deref()))
                .collect();
            history::validate_graph(&isolated, roots.into_iter(), scope, None)?;
            history::validate_selectors(&isolated, &controls, path, scope, tip)?;
        }
        let roots = crate::sync_git_snapshot::GitHistoryRoots {
            active: tip,
            retained,
        };
        if let Some(view) = view {
            crate::content::git_snapshot::install_staged_refs(&isolated, &roots)
                .map_err(|_| malformed())?;
            self.view = Some(view);
        } else {
            // The walk populated an empty ODB with each object exactly once.
            let (closure, _) =
                crate::content::git_snapshot::validate_closure(&isolated, &roots, None)
                    .map_err(|_| malformed())?;
            if closure.len() != objects {
                return Err(malformed());
            }
        }
        Ok(())
    }
}

pub(in crate::plugins) fn walk(
    repo: &Repository,
    roots: Vec<Oid>,
    mut remaining: Option<&mut usize>,
    mut emit: impl FnMut(Oid, ObjectType, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut seen = HashSet::new();
    let mut pending = roots
        .into_iter()
        .map(|id| (id, ObjectType::Commit, 0))
        .collect::<Vec<_>>();
    while let Some((id, kind, depth)) = pending.pop() {
        if depth > MAX_DEPTH + 2 {
            return Err(malformed());
        }
        if !seen.insert(id) {
            continue;
        }
        let body = object(repo, id, kind, MAX_FILE as usize)?;
        let size = body.len() + kind.str().len() + body.len().to_string().len() + 2;
        if size > history::MAX_INFLATED_OBJECT {
            return Err(malformed());
        }
        if let Some(left) = remaining.as_deref_mut() {
            *left = left.checked_sub(size).ok_or_else(malformed)?;
        }
        match kind {
            ObjectType::Commit => {
                let tree = check_commit(&body)?;
                let commit = repo.find_commit(id).map_err(|_| malformed())?;
                pending.extend(commit.parent_ids().map(|p| (p, ObjectType::Commit, 0)));
                pending.push((tree, ObjectType::Tree, 0));
            }
            ObjectType::Tree => {
                let tree = checked_tree(repo, id, true)?;
                for child in &tree {
                    let kind = if child.filemode_raw() == DIR {
                        ObjectType::Tree
                    } else {
                        ObjectType::Blob
                    };
                    pending.push((child.id(), kind, depth + 1));
                }
            }
            _ => {}
        }
        emit(id, kind, &body)?;
    }
    Ok(())
}

// The detached staging API uses loose files. Their compression is local to
// this adapter; only native Git objects and selectors enter the workspace tree.
pub(in crate::plugins::portable) fn append_object(
    entries: &mut Vec<Entry>,
    budget: &mut EntryBudget,
    fanout: &mut HashSet<u8>,
    path: &str,
    id: Oid,
    kind: ObjectType,
    bytes: &[u8],
) -> io::Result<()> {
    let hex = id.to_string();
    let (first, rest) = hex.split_at(2);
    let prefix = format!("{path}/objects/{first}");
    if fanout.insert(id.as_bytes()[0]) {
        budget.reserve(entries.len(), &prefix, true)?;
        entries.push(Entry {
            path: prefix.clone(),
            bytes: None,
        });
    }
    let path = format!("{prefix}/{rest}");
    budget.reserve(entries.len(), &path, false)?;
    let mut output = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    write!(output, "{} {}\0", kind.str(), bytes.len())?;
    output.write_all(bytes)?;
    let bytes = output.finish()?;
    budget.charge(bytes.len())?;
    entries.push(Entry {
        path,
        bytes: Some(bytes),
    });
    Ok(())
}
