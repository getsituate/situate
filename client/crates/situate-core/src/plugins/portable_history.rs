use super::portable::{Entries, invalid, portable_path};
use flate2::{Decompress, FlushDecompress, Status};
use git2::{ObjectType, Odb, Oid, Repository};
use sha1collisiondetection::Sha1CD;
use std::{collections::HashSet, io, str};

pub(super) const MIGRATION_REFS: &str = "refs/situate/migrations/plugin-manifests/";

pub(super) const HEAD: &[u8] = b"ref: refs/heads/main\n";
pub(super) const CONFIG: &[u8] =
    b"[core]\n\tbare = true\n\trepositoryformatversion = 0\n\tfsyncObjectFiles = true\n";
pub(super) const MAX_INFLATED_OBJECT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Source,
    Draft,
    Text,
}

impl Scope {
    pub(super) fn for_history(path: &str) -> Self {
        match path.split('/').nth(2) {
            Some("config" | "data") => Self::Text,
            Some("drafts") => Self::Draft,
            _ => Self::Source,
        }
    }

    pub(super) fn validate_object(self, kind: ObjectType, data: &[u8]) -> io::Result<()> {
        if self == Self::Text && kind == ObjectType::Blob && str::from_utf8(data).is_err() {
            return Err(invalid("Invalid plugin storage text"));
        }
        Ok(())
    }
}

pub(super) fn entry(parts: &[&str], directory: bool) -> bool {
    match (parts, directory) {
        (["objects" | "refs" | "hooks" | "info"], true)
        | (["objects", "pack" | "info"], true)
        | (["refs", "heads" | "tags" | "situate"], true)
        | (["refs", "situate", "migrations"], true)
        | (["refs", "situate", "migrations", "plugin-manifests"], true)
        | (["HEAD" | "config" | "description"], false)
        | (["info", "exclude"], false)
        | (["hooks", "README.sample"], false)
        | (["refs", "heads", "main"], false) => true,
        (["objects", prefix], true) => hex(prefix, 2),
        (["objects", prefix, suffix], false) => hex(prefix, 2) && hex(suffix, 38),
        (["refs", "situate", "migrations", "plugin-manifests", source], false) => hex(source, 40),
        _ => false,
    }
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn validate(
    files: &Entries<'_>,
    history: &str,
    scope: Scope,
    manifest: Option<(&str, &str)>,
    remaining: &mut usize,
) -> io::Result<(Repository, Oid)> {
    let invalid = || invalid("Unsupported plugin history");
    let head = validate_controls(files, history)?;
    let (repo, objects) = loose_objects(files, history, scope, remaining)?;
    let migrated = validate_selectors(&repo, files, history, scope, head)?;
    validate_graph(
        &repo,
        std::iter::once(head).chain(migrated.iter().copied()),
        scope,
        Some(objects),
    )?;
    if let Some((plugin, revision)) = manifest {
        let revision = Oid::from_str(revision).map_err(|_| invalid())?;
        if revision != head
            && !migrated.contains(&revision)
            && !repo
                .graph_descendant_of(head, revision)
                .map_err(|_| invalid())?
        {
            return Err(invalid());
        }
        let commit = repo.find_commit(revision).map_err(|_| invalid())?;
        let tree = commit.tree().map_err(|_| invalid())?;
        super::validate_sources(plugin, |path, limit| {
            let error = super::PluginError::InvalidManifest;
            let entry = tree.get_path(path.as_ref()).map_err(|_| error)?;
            let blob = repo.find_blob(entry.id()).map_err(|_| error)?;
            if blob.size() as u64 > limit {
                return Err(error);
            }
            String::from_utf8(blob.content().to_vec()).map_err(|_| error)
        })
        .map_err(io::Error::other)?;
    }
    Ok((repo, head))
}

pub(super) fn validate_selectors(
    repo: &Repository,
    files: &Entries<'_>,
    history: &str,
    scope: Scope,
    head: Oid,
) -> io::Result<Vec<Oid>> {
    let invalid = || invalid("Unsupported plugin history");
    let directory = format!("{history}/{MIGRATION_REFS}");
    let mut migrated = Vec::new();
    for (&path, &bytes) in files {
        let Some(source) = path.strip_prefix(&directory) else {
            continue;
        };
        let target = parse_ref(bytes.ok_or_else(invalid)?)?;
        let source = Oid::from_str(source).map_err(|_| invalid())?;
        if scope != Scope::Source
            || (source != head
                && !repo
                    .graph_descendant_of(head, source)
                    .map_err(io::Error::other)?)
        {
            return Err(invalid());
        }
        crate::content::git_snapshot::validate_manifest_migration(repo, source, target)
            .map_err(|_| invalid())?;
        migrated.push(target);
    }
    Ok(migrated)
}

pub(super) fn validate_controls(files: &Entries<'_>, history: &str) -> io::Result<Oid> {
    let prefix = format!("{history}/");
    let invalid = || invalid("Unsupported plugin history");
    let read = |name| {
        files
            .get(format!("{prefix}{name}").as_str())
            .copied()
            .flatten()
            .ok_or_else(invalid)
    };
    if read("HEAD")? != HEAD {
        return Err(invalid());
    }
    let head = parse_ref(read("refs/heads/main")?)?;
    validate_config(read("config")?)?;
    for (name, hash) in [
        ("description", "9635f1b7e12c045212819dd934d809ef07efa2f4"),
        ("info/exclude", "dd24b7ecc7abe42c13b544f8d4c67a703ed525b4"),
        (
            "hooks/README.sample",
            "9f2aa636543e528d2a59ed0468332a63b479479c",
        ),
    ] {
        if let Some(Some(bytes)) = files.get(format!("{prefix}{name}").as_str())
            && digest(bytes)? != Oid::from_str(hash).map_err(io::Error::other)?
        {
            return Err(invalid());
        }
    }

    Ok(head)
}

fn loose_objects(
    files: &Entries<'_>,
    history: &str,
    scope: Scope,
    remaining: &mut usize,
) -> io::Result<(Repository, usize)> {
    let invalid = || invalid("Unsupported plugin history object");
    let prefix = format!("{history}/");
    // Validate loose objects without opening repository config or resolving alternates.
    let odb = Odb::new().map_err(io::Error::other)?;
    let _memory = odb.add_new_mempack_backend(1).map_err(io::Error::other)?;
    let mut objects = 0;
    let mut inflated = vec![0; MAX_INFLATED_OBJECT + 1];
    let object_prefix = format!("{prefix}objects/");
    for (&path, bytes) in files {
        let Some((name, bytes)) = path.strip_prefix(&object_prefix).zip(*bytes) else {
            continue;
        };
        let (id, kind, data) = decode_object(name, bytes, scope, &mut inflated, remaining)?;
        if odb.write(kind, data).map_err(io::Error::other)? != id {
            return Err(invalid());
        }
        objects += 1;
    }
    let repo = Repository::from_odb(odb).map_err(io::Error::other)?;
    Ok((repo, objects))
}

pub(super) fn decode_object<'a>(
    name: &str,
    bytes: &[u8],
    scope: Scope,
    inflated: &'a mut [u8],
    remaining: &mut usize,
) -> io::Result<(Oid, ObjectType, &'a [u8])> {
    let invalid = || invalid("Unsupported plugin history object");
    let mut decoder = Decompress::new(true);
    let limit = inflated.len().min(remaining.saturating_add(1));
    if decoder
        .decompress(bytes, &mut inflated[..limit], FlushDecompress::Finish)
        .map_err(|_| invalid())?
        != Status::StreamEnd
        || decoder.total_in() != bytes.len() as u64
    {
        return Err(invalid());
    }
    let len = decoder.total_out() as usize;
    if len > MAX_INFLATED_OBJECT || len > *remaining {
        return Err(invalid());
    }
    *remaining -= len;
    let raw = &inflated[..len];
    let nul = raw.iter().position(|&b| b == 0).ok_or_else(invalid)?;
    let data = &raw[nul + 1..];
    let (kind, size) = str::from_utf8(&raw[..nul])
        .ok()
        .and_then(|header| header.split_once(' '))
        .ok_or_else(invalid)?;
    let kind = match kind {
        "commit" => ObjectType::Commit,
        "tree" => ObjectType::Tree,
        "blob" => ObjectType::Blob,
        _ => return Err(invalid()),
    };
    scope.validate_object(kind, data)?;
    let id = Oid::from_str(&name.replace('/', "")).map_err(|_| invalid())?;
    if size != data.len().to_string() || digest(raw)? != id {
        return Err(invalid());
    }
    Ok((id, kind, data))
}

pub(super) fn parse_ref(bytes: &[u8]) -> io::Result<Oid> {
    let text =
        str::from_utf8(bytes).map_err(|_| invalid("Unsupported plugin history reference"))?;
    let value = text
        .strip_suffix('\n')
        .filter(|name| hex(name, 40))
        .ok_or_else(|| invalid("Unsupported plugin history reference"))?;
    Oid::from_str(value).map_err(|_| invalid("Unsupported plugin history reference"))
}

pub(super) fn validate_graph(
    repo: &Repository,
    roots: impl Iterator<Item = Oid>,
    scope: Scope,
    objects: Option<usize>,
) -> io::Result<()> {
    let invalid = || invalid("Unsupported plugin history tree");
    let odb = repo.odb().map_err(io::Error::other)?;
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = roots
        .map(|root| (root, ObjectType::Commit, false))
        .collect();
    while let Some((id, kind, root)) = pending.pop() {
        if odb.read_header(id).map_err(|_| invalid())?.1 != kind {
            return Err(invalid());
        }
        if !seen.insert((id, root)) {
            continue;
        }
        match kind {
            ObjectType::Commit => {
                let commit = repo.find_commit(id).map_err(|_| invalid())?;
                pending.push((commit.tree_id(), ObjectType::Tree, true));
                pending.extend(commit.parent_ids().map(|p| (p, ObjectType::Commit, false)));
            }
            ObjectType::Tree => {
                let tree = repo.find_tree(id).map_err(|_| invalid())?;
                let mut names = HashSet::new();
                let mut previous = Vec::new();
                for item in tree.iter() {
                    let name = item.name().map_err(|_| invalid())?;
                    let kind = match item.filemode_raw() {
                        0o040000 => ObjectType::Tree,
                        0o100644 | 0o100755 => ObjectType::Blob,
                        _ => return Err(invalid()),
                    };
                    // ContentStore can snapshot an empty marker for config, data and drafts.
                    let allowed = if name == ".situate" {
                        root && scope != Scope::Source
                            && kind == ObjectType::Tree
                            && repo.find_tree(item.id()).is_ok_and(|tree| tree.is_empty())
                    } else if root && scope == Scope::Draft {
                        name == "code" && kind == ObjectType::Tree
                    } else {
                        portable_path(name)
                            && (scope == Scope::Text || super::source_path(name).is_ok())
                    };
                    let mut key = name.as_bytes().to_vec();
                    key.push(if kind == ObjectType::Tree { b'/' } else { 0 });
                    if !allowed
                        || name.contains('/')
                        || !names.insert(name.to_ascii_lowercase())
                        || previous >= key
                    {
                        return Err(invalid());
                    }
                    previous = key;
                    pending.push((item.id(), kind, false));
                }
            }
            _ => {}
        }
    }
    if let Some(objects) = objects
        && seen
            .into_iter()
            .map(|(id, _)| id)
            .collect::<HashSet<_>>()
            .len()
            != objects
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn digest(bytes: &[u8]) -> io::Result<Oid> {
    let mut digest = Sha1CD::default();
    digest.update(bytes);
    let digest = digest.finalize_cd().map_err(io::Error::other)?;
    Oid::from_bytes(&digest).map_err(io::Error::other)
}

pub(super) fn validate_config(bytes: &[u8]) -> io::Result<()> {
    let invalid = || invalid("Unsupported plugin history configuration");
    let mut lines = str::from_utf8(bytes).map_err(|_| invalid())?.lines();
    if lines.next() != Some("[core]") {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    for line in lines {
        let (key, value) = line.trim().split_once(" = ").ok_or_else(invalid)?;
        if !seen.insert(key)
            || !match key {
                "bare" => value == "true",
                "repositoryformatversion" => value == "0",
                "filemode" | "ignorecase" | "symlinks" | "precomposeunicode"
                | "fsyncObjectFiles" => matches!(value, "true" | "false"),
                _ => false,
            }
        {
            return Err(invalid());
        }
    }
    if !seen.contains("bare") || !seen.contains("repositoryformatversion") {
        return Err(invalid());
    }
    Ok(())
}
