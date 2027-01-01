use super::*;
use crate::{
    conversation_history::{
        ConversationMetadata, open_dir,
        portable::{
            fork::{records, write_alias},
            identities,
        },
    },
    durable_storage::{rename_noreplace, sync_directory},
};
use cap_fs_ext::DirExt;
use std::io::Seek;

pub(super) fn is_copy_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|value| value.get_version_num() == 8)
}

// Only tree-derived copies need a search for the original signed edit.
// The UUID tag is a lookup hint; matching still requires the full derived ID.
const TREE_COPY_TAG: &[u8] = b"ct";

fn may_have_tree_source(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|value| {
        value.get_version_num() == 8 && value.as_bytes().starts_with(TREE_COPY_TAG)
    })
}

// Both peers see the same edited tree, irrespective of which one deleted the chat.
pub(super) fn copy_id(edited: Oid) -> String {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(b"situate-chat-delete-edit-v1");
    hash.update(edited.as_bytes());
    let mut bytes: [u8; 16] = hash.finish().as_ref()[..16].try_into().expect("SHA-256");
    bytes[..TREE_COPY_TAG.len()].copy_from_slice(TREE_COPY_TAG);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

pub(super) fn copy_incoming(
    repo: &Repository,
    original: &str,
    edited: Oid,
    copies: &std::collections::BTreeMap<String, String>,
) -> io::Result<(String, Oid, String)> {
    let copy = copies
        .get(original)
        .cloned()
        .unwrap_or_else(|| copy_id(edited));
    let edited = if let Some(parent) = origin(repo, edited)?
        && let Some(target) = copies.get(&parent)
    {
        reidentify(repo, edited, &parent, target)?.0
    } else {
        edited
    };
    let (tree, title) = reidentify(repo, edited, original, &copy)?;
    Ok((copy, tree, title))
}

pub(super) fn reidentify(
    repo: &Repository,
    edited: Oid,
    original: &str,
    copy: &str,
) -> io::Result<(Oid, String)> {
    let chat = repo.find_tree(edited).map_err(io::Error::other)?;
    let oid = chat
        .get_name("metadata.json")
        .ok_or_else(invalid_bundle)?
        .id();
    let blob = repo.find_blob(oid).map_err(io::Error::other)?;
    let mut metadata = String::from_utf8(blob.content().to_vec()).map_err(|_| invalid_bundle())?;
    let parsed: ConversationMetadata =
        serde_json::from_str(&metadata).map_err(|_| invalid_bundle())?;
    identities::reidentify(&mut metadata, |id| {
        if id == original {
            copy.to_owned()
        } else {
            id.to_owned()
        }
    })?;
    let mut updated = repo.treebuilder(Some(&chat)).map_err(io::Error::other)?;
    let next = repo.blob(metadata.as_bytes()).map_err(io::Error::other)?;
    updated
        .insert("metadata.json", next, 0o100644)
        .map_err(io::Error::other)?;
    Ok((updated.write().map_err(io::Error::other)?, parsed.title))
}

// Walk back to the first signed edit since the common version. A receiver
// that missed this edit must choose the same ID as one that installed it.
pub(super) fn first_edit(
    repo: &Repository,
    id: &str,
    base: Oid,
    incoming: Oid,
    publications: impl Iterator<Item = Oid>,
) -> io::Result<Oid> {
    let mut first = incoming;
    for root in publications {
        let Some(previous) = published_chat(repo, root, id)? else {
            break;
        };
        if previous == base {
            break;
        }
        if previous == first {
            continue;
        }
        if !stream::git_tree::retains_copy(repo, previous, first)? {
            break;
        }
        first = previous;
    }
    Ok(first)
}

fn published_chat(repo: &Repository, root: Oid, id: &str) -> io::Result<Option<Oid>> {
    let root = repo.find_tree(root).map_err(io::Error::other)?;
    let Some(chats) = root.get_name("chats") else {
        return Ok(None);
    };
    let chats = repo.find_tree(chats.id()).map_err(io::Error::other)?;
    Ok(chats.get_name(id).map(|entry| entry.id()))
}

pub(super) fn proposed_copy_was_deleted(
    repo: &Repository,
    id: &str,
    edited: Oid,
    target: Option<&git2::Tree<'_>>,
    publications: impl Iterator<Item = Oid>,
) -> io::Result<bool> {
    let copy = copy_id(edited);
    if target.is_some_and(|tree| tree.get_name(&copy).is_some()) {
        return Ok(false);
    }
    for root in publications {
        if let Some(published) = published_chat(repo, root, &copy)?
            && stream::git_tree::retains_copy(
                repo,
                reidentify(repo, edited, id, &copy)?.0,
                published,
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// A locally preserved copy can be published and deleted between the two
// endpoints. Only publications after the signed base prove such a deletion.
pub(super) fn skipped_deletions(
    repo: &Repository,
    count: usize,
    prior: Option<&git2::Tree<'_>>,
    (snapshot, local): (&ChatSnapshot, Option<&git2::Tree<'_>>),
    target: Option<&git2::Tree<'_>>,
    publications: impl Iterator<Item = Oid> + Clone,
) -> io::Result<std::collections::BTreeMap<String, Oid>> {
    let mut skipped = std::collections::BTreeMap::new();
    let Some(local) = local else {
        return Ok(skipped);
    };
    let mut candidates = std::collections::BTreeMap::new();
    for entry in local.iter() {
        let id = entry.name().map_err(|_| invalid_bundle())?;
        if is_copy_id(id)
            && prior.is_none_or(|tree| tree.get_name(id).is_none())
            && target.is_none_or(|tree| tree.get_name(id).is_none())
        {
            candidates.insert(id.to_owned(), entry.id());
        }
    }
    if candidates.is_empty() {
        return Ok(skipped);
    }
    let mut compared = std::collections::BTreeSet::new();
    for (index, root) in publications.clone().take(count).enumerate() {
        if candidates.is_empty() {
            break;
        }
        let root = repo.find_tree(root).map_err(io::Error::other)?;
        if let Some(chats) = root.get_name("chats") {
            let tree = repo.find_tree(chats.id()).map_err(io::Error::other)?;
            candidates.retain(|id, current| {
                let Some(chat) = tree.get_name(id) else {
                    return true;
                };
                // Any signed version equal to ours proves the deletion
                // superseded it, even if the publisher edited it again.
                skipped.insert(id.clone(), chat.id());
                chat.id() != *current
            });
            if candidates.is_empty()
                || !tree.iter().any(|entry| {
                    entry.name().is_ok_and(|id| {
                        may_have_tree_source(id)
                            && local.get_name(id).is_none()
                            && target.is_none_or(|t| t.get_name(id).is_none())
                            && compared.insert(entry.id())
                    })
                })
            {
                continue;
            }
            let earlier = publications.clone().skip(index + 1);
            let sources =
                copy_sources(repo, prior, (snapshot, Some(local)), &tree, earlier.clone())?;
            for (id, (original, offset)) in sources {
                let Some((wire, published)) = equivalent_copies(
                    repo,
                    &id,
                    original,
                    prior,
                    (snapshot, Some(local)),
                    &tree,
                    earlier.clone().skip(offset),
                )?
                else {
                    continue;
                };
                if !candidates.contains_key(&wire)
                    || target.is_some_and(|t| t.get_name(&published).is_some())
                {
                    continue;
                }
                let version = tree.get_name(&published).ok_or_else(invalid_bundle)?.id();
                let normalized = reidentify(repo, version, &published, &wire)?.0;
                if candidates.get(&wire) == Some(&normalized) {
                    candidates.remove(&wire);
                }
                skipped.insert(wire, normalized);
            }
        }
    }
    Ok(skipped)
}

// An intervening publication can remove the original before either receiver
// publishes its copy. Start each comparison at the last signed version that
// still contained the original, never at an unrelated local checkpoint.
pub(super) fn copy_sources(
    repo: &Repository,
    prior: Option<&git2::Tree<'_>>,
    (snapshot, local): (&ChatSnapshot, Option<&git2::Tree<'_>>),
    target: &git2::Tree<'_>,
    publications: impl Iterator<Item = Oid>,
) -> io::Result<std::collections::BTreeMap<String, (Oid, usize)>> {
    let mut pending = std::collections::BTreeSet::new();
    for entry in target.iter() {
        let id = entry.name().map_err(|_| invalid_bundle())?;
        if may_have_tree_source(id)
            && prior.is_none_or(|tree| tree.get_name(id).is_none())
            && local
                .and_then(|tree| tree.get_name(id))
                .is_none_or(|here| here.id() != entry.id())
        {
            pending.insert(id.to_owned());
        }
    }
    let mut sources = std::collections::BTreeMap::new();
    if pending.is_empty() {
        return Ok(sources);
    }
    // A published copy only needs a common source if we independently
    // preserved or deleted a version that the signed base does not contain.
    let continued = |id: &str, current: Oid| {
        target.get_name(id).is_none()
            && prior
                .and_then(|tree| tree.get_name(id))
                .is_some_and(|old| old.id() != current)
    };
    let counterpart = local.is_some_and(|tree| {
        tree.iter().any(|entry| {
            entry.name().is_ok_and(|id| {
                continued(id, entry.id())
                    || may_have_tree_source(id)
                        && prior.is_none_or(|tree| tree.get_name(id).is_none())
                        && target
                            .get_name(id)
                            .is_none_or(|other| other.id() != entry.id())
            })
        })
    });
    if !counterpart && !snapshot.has_copy_deletions()? {
        return Ok(sources);
    }
    let mut latest = std::collections::BTreeMap::new();
    let mut previous = None;
    for (offset, tree) in std::iter::once(Ok(prior.cloned()))
        .chain(publications.map(|root| {
            let root = repo.find_tree(root).map_err(io::Error::other)?;
            root.get_name("chats")
                .map(|entry| repo.find_tree(entry.id()))
                .transpose()
                .map_err(io::Error::other)
        }))
        .enumerate()
    {
        if pending.is_empty() {
            break;
        }
        let Some(tree) = tree? else { continue };
        if previous == Some(tree.id()) {
            continue;
        }
        previous = Some(tree.id());
        for entry in tree.iter() {
            let id = entry.name().map_err(|_| invalid_bundle())?;
            if local
                .and_then(|tree| tree.get_name(id))
                .is_some_and(|here| !continued(id, here.id()))
                || target.get_name(id).is_some()
            {
                continue;
            }
            let source = latest.entry(id.to_owned()).or_insert((entry.id(), offset));
            if pending.remove(&copy_id(entry.id())) {
                sources.insert(id.to_owned(), *source);
            }
        }
    }
    Ok(sources)
}

// Different deletion baselines can give the same continuation two IDs.
// Check the common signed version before reconciling later edits and archive flags.
pub(super) fn equivalent_copies(
    repo: &Repository,
    id: &str,
    original: Oid,
    prior: Option<&git2::Tree<'_>>,
    (snapshot, local): (&ChatSnapshot, Option<&git2::Tree<'_>>),
    target: &git2::Tree<'_>,
    publications: impl Iterator<Item = Oid>,
) -> io::Result<Option<(String, String)>> {
    let mut here = None;
    if let Some(current) = local.and_then(|tree| tree.get_name(id))
        && prior
            .and_then(|tree| tree.get_name(id))
            .is_some_and(|base| base.id() == original)
        && stream::git_tree::retains_copy(repo, original, current.id())?
    {
        here = Some(id.to_owned());
    }
    let mut there = None;
    let mut last = None;
    for version in std::iter::once(Ok(Some(original)))
        .chain(publications.map(|root| published_chat(repo, root, id)))
    {
        let Some(version) = version? else { break };
        if last == Some(version) {
            continue;
        }
        last = Some(version);
        let copy = copy_id(version);
        if prior.is_some_and(|tree| tree.get_name(&copy).is_some()) {
            continue;
        }
        let left = local.and_then(|tree| tree.get_name(&copy));
        let right = target.get_name(&copy);
        let deleted = if left.is_none() && here.is_none() {
            snapshot.deleted_copy(&copy)?
        } else {
            None
        };
        if left.is_none() && right.is_none() && deleted.is_none() {
            continue;
        }
        if !stream::git_tree::retains_copy(repo, version, original)? {
            continue;
        }
        let expected = reidentify(repo, original, id, &copy)?.0;
        if let Some(entry) = left
            && stream::git_tree::retains_copy(repo, expected, entry.id())?
        {
            here.get_or_insert_with(|| copy.clone());
        } else if let Some(deleted) = deleted {
            let digest = stream::git_tree::copy_digest(repo, &copy, expected)?;
            if deleted == digest || snapshot.installed_copy(&copy)? == Some(digest) {
                here = Some(copy.clone());
            }
        }
        if let Some(entry) = right
            && stream::git_tree::retains_copy(repo, expected, entry.id())?
        {
            there.get_or_insert(copy);
        }
        if here.is_some() && there.is_some() {
            break;
        }
    }
    Ok(here.zip(there))
}

// A copy keeps the ID of the first signed edit we preserved, even when
// the peer publishes more turns before learning of the deletion.
pub(super) fn preserved_continuation(
    repo: &Repository,
    id: &str,
    base: Oid,
    incoming: Oid,
    local: &git2::Tree<'_>,
    target: &git2::Tree<'_>,
    publications: impl Iterator<Item = Oid>,
) -> io::Result<Option<(String, Oid, Oid, String)>> {
    if !stream::git_tree::retains_copy(repo, base, incoming)? {
        return Ok(None);
    }
    let candidates = std::iter::once(Ok(Some(base)))
        .chain(publications.map(|root| published_chat(repo, root, id)));
    let mut checked = std::collections::BTreeSet::new();
    for version in candidates {
        let Some(version) = version? else { continue };
        if !checked.insert(version) {
            continue;
        }
        let copy = copy_id(version);
        let Some(installed) = local.get_name(&copy) else {
            continue;
        };
        if target.get_name(&copy).is_some() {
            continue;
        }
        let installed = installed.id();
        let original = reidentify(repo, base, id, &copy)?.0;
        let (next, title) = reidentify(repo, incoming, id, &copy)?;
        if installed == next || installed == original {
            return Ok(Some((copy, installed, next, title)));
        }
        if let Some(archived) =
            merge_archive(repo, original, installed, next).map_err(io::Error::other)?
            && let Some(merged) =
                metadata::merge_title(repo, original, installed, next, archived, false)?
        {
            return Ok(Some((copy, installed, merged, title)));
        }
    }
    Ok(None)
}

pub(super) fn published_title_fork(
    repo: &Repository,
    id: &str,
    current: Oid,
    target: &git2::Tree<'_>,
) -> io::Result<Option<String>> {
    let copy = copy_id(current);
    let Some(published) = target.get_name(&copy) else {
        return Ok(None);
    };
    let expected = reidentify(repo, current, id, &copy)?.0;
    Ok(stream::git_tree::retains_copy(repo, expected, published.id())?.then_some(copy))
}

// Check the three archive states against the original alias or the
// installation digest when no signed publication still contains the copy.
pub(super) fn archive_base(
    repo: &Repository,
    tree: Oid,
    id: &str,
    previous: Option<&str>,
    installed: Option<[u8; 32]>,
) -> io::Result<Option<Oid>> {
    let chat = repo.find_tree(tree).map_err(io::Error::other)?;
    let mut candidate = repo.treebuilder(Some(&chat)).map_err(io::Error::other)?;
    for flag in [None, Some(b"false".as_slice()), Some(b"true".as_slice())] {
        if let Some(value) = flag {
            let oid = repo.blob(value).map_err(io::Error::other)?;
            candidate
                .insert("archive.json", oid, 0o100644)
                .map_err(io::Error::other)?;
        } else if chat.get_name("archive.json").is_some() {
            candidate.remove("archive.json").map_err(io::Error::other)?;
        }
        let oid = candidate.write().map_err(io::Error::other)?;
        if let Some(previous) = previous
            && copy_id(reidentify(repo, oid, id, previous)?.0) == id
        {
            return Ok(Some(oid));
        }
        if let Some(installed) = installed
            && stream::git_tree::copy_digest(repo, id, oid)? == installed
        {
            return Ok(Some(oid));
        }
    }
    Ok(None)
}

pub(super) fn origin(repo: &Repository, chat: Oid) -> io::Result<Option<String>> {
    Ok(metadata::read(repo, chat)?
        .development
        .and_then(|d| d.origin_conversation_id))
}

// The peer may publish again before receiving our origin translation.
pub(super) fn align_incoming_origin(
    repo: &Repository,
    base: &mut Oid,
    here: Oid,
    there: Oid,
    local: &git2::Tree<'_>,
) -> io::Result<Oid> {
    if !translated_origin(repo, *base, here, local)? {
        return Ok(there);
    }
    let old = origin(repo, *base)?.ok_or_else(invalid_bundle)?;
    if origin(repo, there)?.as_ref() != Some(&old) {
        return Ok(there);
    }
    let new = origin(repo, here)?.ok_or_else(invalid_bundle)?;
    *base = reidentify(repo, *base, &old, &new)?.0;
    Ok(reidentify(repo, there, &old, &new)?.0)
}

pub(super) fn local_origin_update(
    repo: &Repository,
    base: &mut Oid,
    here: Oid,
    there: Oid,
    target: &git2::Tree<'_>,
) -> io::Result<Option<(Oid, bool)>> {
    if !translated_origin(repo, *base, there, target)? {
        return Ok(None);
    }
    let old = origin(repo, *base)?.ok_or_else(invalid_bundle)?;
    let new = origin(repo, there)?.ok_or_else(invalid_bundle)?;
    let translated = reidentify(repo, *base, &old, &new)?.0;
    let only_origin = translated == there;
    match origin(repo, here)? {
        Some(id) if id == old => {
            let linked = reidentify(repo, here, &old, &new)?.0;
            Ok(Some((linked, !only_origin && linked != there)))
        }
        Some(id) if id == new => {
            // Compare subsequent edits in the same identity space as both branches.
            *base = translated;
            Ok(only_origin.then_some((here, false)))
        }
        _ => Ok(None),
    }
}

pub(super) fn translated_origin(
    repo: &Repository,
    current: Oid,
    next: Oid,
    target: &git2::Tree<'_>,
) -> io::Result<bool> {
    let Some(old) = origin(repo, current)? else {
        return Ok(false);
    };
    let Some(copy) = origin(repo, next)? else {
        return Ok(false);
    };
    // A receiver may skip both the publication that preserved the origin
    // and the one that deleted it. Its dependent still names the copy.
    // A branch split keeps both origins; deletion keeps only the copy.
    Ok(old != copy
        && (uuid::Uuid::parse_str(&copy).is_ok_and(|id| id.get_version_num() == 8)
            || (target.get_name(&old).is_none() && target.get_name(&copy).is_some())))
}

// Installing a new physical copy does not create an alias. Reproduce the
// origin translation that the editing device gets from its local alias.
pub(super) fn link_origins(
    repo: &Repository,
    local: &git2::Tree<'_>,
    copies: &std::collections::BTreeMap<String, String>,
    pending: &mut std::collections::BTreeMap<String, PendingChat>,
) -> io::Result<bool> {
    let mut waiting = false;
    for entry in local.iter() {
        let id = entry.name().map_err(|_| invalid_bundle())?;
        let Some(origin) = origin(repo, entry.id())? else {
            continue;
        };
        let Some(copy) = copies.get(&origin) else {
            continue;
        };
        let (next, _) = reidentify(repo, entry.id(), &origin, copy)?;
        if local.get_name(&origin).is_some() {
            if pending
                .get(id)
                .is_some_and(|change| change.next == Some(next))
            {
                pending.remove(id);
            }
        } else if local.get_name(copy).is_none() || pending.contains_key(id) {
            // A pending split can leave two children pointing at the old ID.
            // Revisit both once the new origin and branches are installed.
            waiting = true;
        } else {
            pending.insert(
                id.to_owned(),
                PendingChat {
                    id: id.to_owned(),
                    position: None,
                    title_copy: None,
                    shared_empty_history: false,
                    current: Some(entry.id()),
                    next: Some(next),
                    diverged: false,
                    relink: true,
                    intermediate: false,
                    copy: None,
                    complete: false,
                },
            );
        }
    }
    Ok(waiting)
}

// Only the portable identity moves. Open panes, queued inputs and device-only
// records keep their physical chat, as they do for a branch split.
pub(super) fn keep_local(
    local: &ChatSnapshot,
    wire: &str,
    copy: String,
    parent: &Path,
    limit: u64,
) -> io::Result<ChatStep> {
    if local.verified.contains(&copy) {
        return Err(invalid_bundle());
    }
    let mut file = tempfile::tempfile_in(parent)?;
    local.write_stream(&mut file)?;
    file.rewind()?;
    let stage = reconstruct_stream(file, parent, limit)?;
    let storage = open_records(&stage, "portable-validation")?;
    let title = storage
        .read_conversation_metadata(wire)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?
        .title;
    let root = storage.dir.open_dir_nofollow("conversations")?;
    let aliases = records(&root)?;
    let record = open_dir(&aliases, &copy, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?;
    write_alias(&record, wire, wire)?;
    let after = ChatTrees::default().git_snapshot(&storage, limit)?.digest();
    Ok(ChatStep {
        after,
        complete: false,
        received_chat: None,
        copy: Some((local.identities.physical(wire).to_owned(), title)),
        action: ChatAction::Change(ChatChange {
            before: local.digest(),
            after,
            limit,
            change: Change::Delete {
                wire: wire.to_owned(),
                retain: Some((stage, copy)),
            },
        }),
    })
}

fn checked_files(root: &cap_std::fs::Dir, id: &str) -> io::Result<impl Eq + use<>> {
    let chat = root.open_dir_nofollow(id)?;
    for entry in chat.entries()? {
        let entry = entry?;
        if crate::ignored_files::local_artifact(&entry)?
            && entry.file_name().to_str().is_some_and(|name| {
                [
                    ".DS_Store",
                    "Thumbs.db",
                    "ehthumbs.db",
                    "ehthumbs_vista.db",
                    "Desktop.ini",
                ]
                .iter()
                .any(|cache| name.eq_ignore_ascii_case(cache))
            })
        {
            continue;
        }
        if !entry.file_type()?.is_file()
            || !matches!(
                entry.file_name().to_str(),
                Some("metadata.json" | "history.jsonl" | "archive.json")
            )
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    continuation::file_stamps(&chat)
}

#[test]
fn an_external_save_at_retirement_restores_the_directory_instead_of_removing_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".situate")).unwrap();
    let storage = Storage::open(&dir.path().canonicalize().unwrap(), "receiver").unwrap();
    for file in ["history.jsonl", "external.txt"] {
        let id = if file == "history.jsonl" {
            "first"
        } else {
            "second"
        };
        storage.create_conversation(id, "Keep").unwrap();
        let _lock = storage.lock_conversation(true).unwrap();
        let root = storage.dir.open_dir_nofollow("conversations").unwrap();
        let before = checked_files(&root, id).unwrap();
        let result = storage.delete_conversation_unlocked(id, |parent, retired| {
            parent
                .open_dir_nofollow(retired)?
                .write(file, "External edit")?;
            if checked_files(parent, retired)? != before {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(
            root.open_dir_nofollow(id).unwrap().read(file).unwrap(),
            b"External edit"
        );
    }
}

pub(super) fn install(
    storage: &Storage,
    wire: &str,
    before: [u8; 32],
    after: [u8; 32],
    limit: u64,
    trees: &ChatTrees,
    keep: Option<(StagedConversations, String)>,
) -> io::Result<()> {
    let _chats = storage
        .lock_conversation(true)
        .map_err(addition::lock_error)?;
    let _attachments = storage
        .lock_named("attachments.lock")
        .map_err(addition::lock_error)?;
    let root = storage.dir.open_dir_nofollow("conversations")?;
    let identities = identities::for_directory(&root)?;
    let physical = identities.physical(wire);
    let stamp = continuation::chat_stamp(&root, physical)?;
    let before_files = if keep.is_none() {
        Some(checked_files(&root, physical)?)
    } else {
        None
    };
    let snapshot = trees.check_destination(storage, limit, wire)?;
    if snapshot.digest() != before
        || stamp != continuation::chat_stamp(&root, physical)?
        || (keep.is_none() && snapshot.has_draft(wire)?)
    {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if let Some((stage, copy)) = &keep {
        identities.check_capacity()?;
        if identities.physical(copy) != copy || identities.wire(copy) != copy {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let source = open_records(stage, "portable-validation")?;
        let staged = source.dir.open_dir_nofollow("conversations")?;
        storage
            .record_installed_copy(&staged, copy)
            .map_err(io::Error::other)?;
        let aliases = records(&staged)?;
        write_alias(&aliases.open_dir_nofollow(copy)?, physical, wire)?;
        let destination = records(&root)?;
        let _write = storage
            .begin_chat_write(physical)
            .map_err(addition::lock_error)?;
        rename_noreplace(&aliases, copy, &destination, copy)?;
        sync_directory(&destination)?;
        sync_directory(&aliases)?;
    } else {
        let files = before_files.ok_or_else(invalid_bundle)?;
        let commit = snapshot
            .retained_chat(wire)?
            .map(|chat| chat.begin_removal())
            .transpose()?;
        storage
            .delete_conversation_unlocked(physical, |dir, retired| {
                // A rename changes the directory stamp but not the contained files.
                if snapshot.has_draft(wire)? || checked_files(dir, retired)? != files {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                Ok(())
            })
            .map_err(io::Error::other)?;
        if let Some(commit) = commit {
            commit();
        }
    }
    if trees.check_destination(storage, limit, wire)?.digest() != after {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(())
}
