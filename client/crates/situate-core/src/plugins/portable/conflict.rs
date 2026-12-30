use super::*;
use ring::digest::{Context, SHA256};

pub(crate) enum Action {
    Wait,
    Add,
    Receive,
    Replace,
    Copy(String),
    Retire,
}

pub(crate) struct Pending<'a> {
    pub id: &'a str,
    pub action: Action,
    source: Option<Vec<&'a Entry>>,
}

impl Pending<'_> {
    pub fn update(&self, before: &Records) -> io::Result<Option<ExistingPluginChange>> {
        let local = before.package_entries(self.id);
        let incoming = package_entries(
            self.source
                .as_deref()
                .ok_or_else(|| invalid("Missing package"))?,
        );
        Records::change_between(&local, &incoming, true)
    }

    pub fn candidate(&self, before: &Records) -> io::Result<Records> {
        let mut entries = before.0.clone();
        let package = self.source.as_deref().unwrap_or_default();
        if let Action::Copy(id) = &self.action {
            entries.extend(copy(self.id, id, package)?);
        } else {
            entries.retain(|entry| entry.path.split('/').nth(1) != Some(self.id));
            entries.extend(package.iter().copied().cloned());
        }
        if !entries.iter().any(|entry| entry.path == "plugins") {
            entries.push(Entry {
                path: "plugins".into(),
                bytes: None,
            });
        }
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(Records(entries))
    }
}

impl Records {
    pub(crate) fn has_local_access(&self, root: &Path, id: &str) -> io::Result<bool> {
        let Some(local) = device_activation::local_root(root).map_err(io::Error::other)? else {
            return Ok(false);
        };
        let path = format!("plugins/{id}/.runtime/identity");
        let incarnation = self
            .0
            .iter()
            .find(|e| e.path == path)
            .and_then(|e| e.bytes.as_deref())
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .ok_or_else(|| invalid("Missing plugin identity"))?;
        Ok(device_activation::owner(&local, id, incarnation, false)
            .map_err(io::Error::other)?
            .is_some())
    }

    pub(crate) fn copied_drafts(&self, id: &str) -> Vec<(String, String)> {
        let Some(prefix) = copy_prefix(id) else {
            return Vec::new();
        };
        let drafts = format!("plugins/{id}/drafts/");
        self.0
            .iter()
            .filter_map(|entry| {
                let draft = entry
                    .path
                    .strip_prefix(&drafts)?
                    .strip_suffix("/.situate/plugin-draft.json")?;
                let manifest = format!("{drafts}{draft}/code/plugin.json");
                let name = self
                    .0
                    .binary_search_by(|e| e.path.cmp(&manifest))
                    .ok()
                    .and_then(|i| self.0[i].bytes.as_deref())
                    .and_then(|bytes| parse_manifest(id, bytes).ok())
                    .map_or_else(|| prefix.to_owned(), |m| m.name);
                Some((draft.to_owned(), name))
            })
            .collect()
    }

    pub(crate) fn copy_name(&self, id: &str) -> Option<String> {
        copy_prefix(id)?;
        let path = format!("plugins/{id}/code/plugin.json");
        let bytes = self.0.iter().find(|e| e.path == path)?.bytes.as_deref()?;
        parse_manifest(id, bytes).ok().map(|m| m.name)
    }

    pub(crate) fn pending<'a>(
        &'a self,
        before: &'a Self,
        repo: &git2::Repository,
        base: Option<git2::Oid>,
        target: git2::Oid,
    ) -> io::Result<Vec<Pending<'a>>> {
        let local = before.packages();
        let remote = self.packages();
        let live = git::project(repo, &before.checked_entries(Projection::Transport)?)?;
        let mut steps = Vec::new();
        for id in local
            .keys()
            .chain(remote.keys())
            .copied()
            .collect::<BTreeSet<_>>()
        {
            let here_id = git::package(repo, live, id)?;
            let there_id = git::package(repo, target, id)?;
            if here_id == there_id {
                continue;
            }
            let old = match base {
                Some(base) => git::package(repo, base, id)?,
                None => here_id,
            };
            if there_id == old {
                continue;
            }
            let unchanged = here_id == old;
            let here = local.get(id);
            let there = remote.get(id);
            let (action, source) = if let Some(incoming) = there {
                if unchanged {
                    // A peer may have already forked our branch. Install its exact
                    // copy first, before replacing the branch under its old name.
                    if let Some(current) = here
                        && has_copy(&remote, id, current)?
                    {
                        if !has_copy(&local, id, current)? {
                            (Action::Wait, None)
                        } else {
                            (Action::Replace, there)
                        }
                    } else {
                        (
                            if here.is_some() {
                                Action::Receive
                            } else {
                                Action::Add
                            },
                            there,
                        )
                    }
                } else {
                    if has_copy(&local, id, incoming)? {
                        continue;
                    }
                    let trees = [old, here_id, there_id];
                    if let Some(current) = here
                        && let Some(merged) = merged_package(repo, id, trees, current, incoming)?
                    {
                        if merged == *current {
                            continue;
                        }
                        steps.push(Pending {
                            id,
                            action: Action::Receive,
                            source: Some(merged),
                        });
                        continue;
                    }
                    (Action::Copy(copy_id(id, incoming)), there)
                }
            } else if let Some(current) = here
                && !unchanged
                && !has_copy(&local, id, current)?
            {
                // Retire only on a fresh capture that proves the copy is durable.
                steps.push(Pending {
                    id,
                    action: Action::Wait,
                    source: None,
                });
                (Action::Copy(copy_id(id, current)), here)
            } else {
                (Action::Retire, None)
            };
            steps.push(Pending {
                id,
                action,
                source: source.cloned(),
            });
        }
        steps.sort_by_key(|step| match step.action {
            Action::Add | Action::Receive => 0,
            Action::Copy(_) => 1,
            Action::Wait | Action::Replace | Action::Retire => 2,
        });
        Ok(steps)
    }
}

fn merged_package<'a>(
    repo: &git2::Repository,
    id: &str,
    trees: [Option<git2::Oid>; 3],
    current: &[&'a Entry],
    incoming: &[&'a Entry],
) -> io::Result<Option<Vec<&'a Entry>>> {
    if let [Some(base), Some(local), Some(remote)] = trees
        && let Some(merged) =
            git::merge_package(repo, id, [base, local, remote], current, incoming)?
    {
        return Ok(Some(merged));
    }
    // A later publication can advance an installed source while the rest
    // of the inventory still uses the older base.
    #[cfg(any(target_vendor = "apple", windows))]
    {
        let local = package_entries(current);
        let remote = package_entries(incoming);
        let history = format!("plugins/{id}/.situate/history.git");
        if !local.contains_key(history.as_str()) || !remote.contains_key(history.as_str()) {
            return Ok(None);
        }
        let advances = |from: &Entries<'_>, to: &Entries<'_>| {
            Records::change_between(from, to, false)
                .map(|change| matches!(change, Some(ExistingPluginChange::Source { .. })))
        };
        if advances(&local, &remote)? {
            return Ok(Some(incoming.to_vec()));
        }
        if advances(&remote, &local)? {
            return Ok(Some(current.to_vec()));
        }
    }
    Ok(None)
}

pub(super) fn package_entries<'a>(package: &[&'a Entry]) -> Entries<'a> {
    package
        .iter()
        .map(|e| (e.path.as_str(), e.bytes.as_deref()))
        .collect()
}

pub(in crate::plugins) fn copy_prefix(id: &str) -> Option<&str> {
    let (prefix, suffix) = id.rsplit_once("-conflict-")?;
    (suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())).then_some(prefix)
}

fn copy_id(id: &str, package: &[&Entry]) -> String {
    // History refs identify the immutable objects; loose compression is local.
    let mut hash = Context::new(&SHA256);
    hash.update(b"situate-plugin-copy-v1");
    for entry in package {
        if entry.path.contains("/.situate/history.git/objects/") {
            continue;
        }
        hash.update(&(entry.path.len() as u64).to_be_bytes());
        hash.update(entry.path.as_bytes());
        if let Some(bytes) = &entry.bytes {
            hash.update(&(bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        } else {
            hash.update(&u64::MAX.to_be_bytes());
        }
    }
    let digest = hash.finish();
    let suffix = uuid::Uuid::from_slice(&digest.as_ref()[..16]).expect("16 byte digest");
    let prefix = id[..id.len().min(22)].trim_end_matches('-');
    format!("{prefix}-conflict-{}", suffix.simple())
}

fn has_copy(
    packages: &BTreeMap<&str, Vec<&Entry>>,
    id: &str,
    original: &[&Entry],
) -> io::Result<bool> {
    let name = copy_id(id, original);
    let Some(existing) = packages.get(name.as_str()) else {
        return Ok(false);
    };
    let expected = copy(id, &name, original)?;
    if !existing.iter().copied().eq(&expected) && !preserves_copy(&expected, existing)? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(true)
}

// After a retry, an edited copy is evidence only if its installation still
// contains the original Git revisions, including the manifest rebind.
fn preserves_copy(expected: &[Entry], existing: &[&Entry]) -> io::Result<bool> {
    let seed: Entries = expected
        .iter()
        .map(|e| (e.path.as_str(), e.bytes.as_deref()))
        .collect();
    let current = package_entries(existing);
    let mut budget = MAX_INFLATED;
    let mut covered = Vec::new();
    for &path in seed
        .keys()
        .filter(|path| path.ends_with("/.situate/history.git"))
    {
        if !current.contains_key(path) {
            return Ok(false);
        }
        let old = history::validate_controls(&seed, path)?;
        let scope = history::Scope::for_history(path);
        let (repo, head) = history::validate(&current, path, scope, None, &mut budget)?;
        if head != old && !repo.graph_descendant_of(head, old).unwrap_or(false) {
            return Ok(false);
        }
        let owner = path.strip_suffix(".situate/history.git").unwrap();
        let prefix = match scope {
            history::Scope::Source | history::Scope::Draft => format!("{owner}code/"),
            history::Scope::Text => owner.to_owned(),
        };
        let marker = format!("{owner}.situate");
        let files = seed
            .iter()
            .filter(|(k, _)| {
                !k.strip_prefix(&marker)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
            })
            .map(|(&k, &v)| (k, v))
            .collect();
        let backed = if scope == history::Scope::Draft {
            let tree = repo
                .find_commit(old)
                .and_then(|c| c.tree())
                .map_err(io::Error::other)?;
            let Some(code) = tree.get_name("code") else {
                continue;
            };
            let code = repo.find_tree(code.id()).map_err(io::Error::other)?;
            matches_tree(&code, &files, &prefix)?
        } else {
            matches_code_tree(&repo, old, &files, &prefix)?
        };
        if backed {
            covered.push(prefix);
        }
    }
    Ok(seed.iter().all(|(path, bytes)| {
        if let Some((_, control)) = path.rsplit_once("/.situate/history.git/") {
            return control.starts_with("objects/")
                || control == "refs/heads/main"
                || current.get(path) == Some(bytes);
        }
        current.get(path) == Some(bytes) || covered.iter().any(|prefix| path.starts_with(prefix))
    }))
}

fn incarnation(name: &str, owner: &str) -> String {
    let mut hash = Context::new(&SHA256);
    hash.update(name.as_bytes());
    hash.update(owner.as_bytes());
    uuid::Builder::from_random_bytes(hash.finish().as_ref()[..16].try_into().unwrap())
        .into_uuid()
        .to_string()
}

fn copy(id: &str, name: &str, package: &[&Entry]) -> io::Result<Vec<Entry>> {
    let prefix = format!("plugins/{id}");
    let target = format!("plugins/{name}");
    let mut entries = Vec::new();
    let mut owners = Vec::new();
    for entry in package {
        let relative = &entry.path[prefix.len()..];
        if relative.starts_with("/.runtime/") && relative != "/.runtime/identity" {
            continue;
        }
        let mut bytes = entry.bytes.clone();
        let mut path = format!("{target}{relative}");
        if relative == "/code" {
            owners.push(target.clone());
        } else if relative == "/.runtime/identity" {
            bytes = Some(incarnation(name, id).into_bytes());
        } else if let Some(rest) = relative.strip_prefix("/drafts/") {
            let draft = rest.split('/').next().unwrap();
            let key = incarnation(name, draft);
            path = format!("{target}/drafts/{key}{}", &rest[draft.len()..]);
            // An unfinished manifest is still editable draft text.
            if &rest[draft.len()..] == "/code/plugin.json"
                && bytes
                    .as_deref()
                    .is_some_and(|raw| parse_manifest(id, raw).is_ok())
            {
                owners.push(format!("{target}/drafts/{key}"));
            }
            if &rest[draft.len()..] == "/.situate/plugin-draft.json" {
                bytes = Some(serde_json::to_vec(&drafts::DraftInfo {
                    id: key,
                    plugin_id: name.to_owned(),
                    version: 1,
                })?);
            }
        }
        entries.push(Entry { path, bytes });
    }
    for owner in owners {
        let manifest = format!("{owner}/code/plugin.json");
        let original = entries
            .iter()
            .find(|e| e.path == manifest)
            .and_then(|e| e.bytes.as_deref())
            .ok_or_else(|| invalid("Missing plugin manifest"))?;
        // Preserve values unknown to this reader, including exact JSON numbers.
        let mut json: BTreeMap<String, &serde_json::value::RawValue> =
            serde_json::from_slice(original)?;
        let identity = serde_json::value::to_raw_value(name)?;
        json.insert("id".into(), &identity);
        let rebound = serde_json::to_vec_pretty(&json)?;
        edit(&mut entries, &owner, &manifest, Some(rebound))?;
    }
    let config = format!("{target}/config");
    let selection = format!("{config}/{}", device_setup::SELECTION);
    if entries.iter().any(|e| e.path == selection) {
        edit(&mut entries, &config, &selection, None)?;
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn edit(
    entries: &mut Vec<Entry>,
    owner: &str,
    file: &str,
    replacement: Option<Vec<u8>>,
) -> io::Result<()> {
    let path = format!("{owner}/.situate/history.git");
    let files: Entries = entries
        .iter()
        .map(|e| (e.path.as_str(), e.bytes.as_deref()))
        .collect();
    let scope = history::Scope::for_history(&path);
    let mut limit = MAX_INFLATED;
    let (repo, head) = history::validate(&files, &path, scope, None, &mut limit)?;
    let parent = repo.find_commit(head).map_err(io::Error::other)?;
    let tree = parent.tree().map_err(io::Error::other)?;
    let leaf = file.rsplit('/').next().unwrap();
    // Draft history starts one level above the code directory.
    let draft = scope == history::Scope::Draft;
    let code = if draft {
        tree.get_name("code")
            .map(|entry| repo.find_tree(entry.id()))
            .transpose()
            .map_err(io::Error::other)?
    } else {
        Some(tree.clone())
    };
    let mut builder = repo.treebuilder(code.as_ref()).map_err(io::Error::other)?;
    if let Some(bytes) = &replacement {
        builder
            .insert(leaf, repo.blob(bytes).map_err(io::Error::other)?, 0o100644)
            .map_err(io::Error::other)?;
    } else if tree.get_name(leaf).is_some() {
        builder.remove(leaf).map_err(io::Error::other)?;
    }
    let mut next = builder.write().map_err(io::Error::other)?;
    if draft {
        let mut root = repo.treebuilder(Some(&tree)).map_err(io::Error::other)?;
        root.insert("code", next, 0o040000)
            .map_err(io::Error::other)?;
        next = root.write().map_err(io::Error::other)?;
    }
    let next = repo.find_tree(next).map_err(io::Error::other)?;
    let tip = crate::content::git_snapshot::plugin_copy_commit(&repo, &parent, &next)
        .map_err(io::Error::other)?;
    let mut objects = Vec::new();
    let mut budget = EntryBudget::new();
    let mut fanout = HashSet::new();
    git::revisions::walk(&repo, vec![tip], None, |oid, kind, bytes| {
        let hex = oid.to_string();
        let dir = format!("{path}/objects/{}", &hex[..2]);
        if files.contains_key(dir.as_str()) {
            fanout.insert(oid.as_bytes()[0]);
        }
        if files.contains_key(format!("{dir}/{}", &hex[2..]).as_str()) {
            return Ok(());
        }
        git::revisions::append_object(
            &mut objects,
            &mut budget,
            &mut fanout,
            &path,
            oid,
            kind,
            bytes,
        )
    })?;
    let main = format!("{path}/refs/heads/main");
    for e in entries.iter_mut() {
        if e.path == main {
            e.bytes = Some(format!("{tip}\n").into_bytes());
        }
    }
    entries.retain(|e| e.path != file);
    if replacement.is_some() {
        entries.push(Entry {
            path: file.into(),
            bytes: replacement,
        });
    }
    entries.extend(objects);
    Ok(())
}
