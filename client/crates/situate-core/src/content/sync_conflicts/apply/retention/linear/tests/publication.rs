use super::*;
use crate::{
    content::git_snapshot::restore_history,
    sync_git_snapshot::{CapturedGitHistory, allows_retained_ref, stage_authenticated_history},
    sync_pack::PackPreflightLimits,
};
use cap_std::{ambient_authority, fs::Dir};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_sync_protocol::{
    EntryBody, Head, RecoveryRecord, Scope, SignedEntry, Transition, UnitPosition, VerifiedLog,
    assembly::{AuthenticatedInventory, Descriptor},
    manifest::{Chunk, Manifest, ManifestPolicy, Payload, RetainedRoot},
    seal,
};
use std::{io::Read, num::NonZeroU64, os::unix::fs::PermissionsExt};

const LIMIT: u64 = 1024 * 1024;

fn publish(capture: CapturedGitHistory, stage: &Path) -> ValidatedGitHistory {
    let CapturedGitHistory { roots, mut pack } = capture;
    let mut bytes = Vec::new();
    pack.read_to_end(&mut bytes).unwrap();
    let mut log = VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap();
    let epoch = NonZeroU64::MIN;
    let key = [9; 32];
    let revision = [10; 32];
    let unit = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Payload(0),
        &bytes,
    )
    .unwrap();
    let manifest = Manifest {
        revision,
        parent: None,
        active: roots.active.as_bytes().try_into().unwrap(),
        retained: roots
            .retained
            .iter()
            .map(|(name, oid)| RetainedRoot {
                name: name.clone(),
                commit: oid.as_bytes().try_into().unwrap(),
            })
            .collect(),
        packs: vec![Payload {
            byte_length: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
            chunks: vec![Chunk {
                origin: revision,
                unit: unit.reference,
                segment: None,
            }],
        }],
        exports: vec![],
    };
    let policy = ManifestPolicy {
        max_manifest_bytes: 4096,
        max_retained_refs: 8,
        max_ref_name_bytes: 128,
        max_payload_bytes: LIMIT,
        allows_retained_ref: &allows_retained_ref,
        supported_exports: &[],
    };
    let sealed = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Manifest,
        &manifest.encode(&policy).unwrap(),
    )
    .unwrap();
    let publication = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: epoch,
            previous: log.tip().1,
            head: Head::new(revision, sealed.reference, vec![unit.reference]).unwrap(),
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&publication).unwrap();
    let head = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&head, &key, &sealed.bytes, &policy).unwrap();
    assert_eq!(inventory.manifest(), &manifest);
    let received = GitHistoryRoots::from_manifest(
        inventory.manifest().active,
        inventory
            .manifest()
            .retained
            .iter()
            .map(|r| (r.name.clone(), r.commit)),
    )
    .unwrap();
    assert_eq!(received, roots);
    let pack = inventory
        .assemble(Descriptor::Pack(0), stage, LIMIT, |_| {
            Ok(unit.bytes.as_slice())
        })
        .unwrap();
    stage_authenticated_history(
        inventory.open_assembled_pack(0, pack).unwrap(),
        &received,
        PackPreflightLimits {
            pack_bytes: LIMIT,
            objects: 1024,
            object_bytes: LIMIT,
            inflated_bytes: LIMIT,
        },
        stage,
    )
    .unwrap()
}

fn fixture(name: &str) -> Vec<u8> {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../services/backend/sync-protocol/tests/vectors/manifest_v1.txt"
    ))
    .lines()
    .filter_map(|line| line.split_once(' '))
    .find_map(|(key, value)| (key == name).then_some(value))
    .unwrap()
    .as_bytes()
    .as_chunks::<2>()
    .0
    .iter()
    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
    .collect()
}

fn resolve(local: &Repository, incoming: &Repository, parent: &Path) -> ValidatedGitHistory {
    let tip = |repo: &Repository| repo.head().unwrap().target().unwrap();
    let review =
        crate::content::sync_conflicts::plan_conflicts(local, tip(local), incoming, tip(incoming))
            .unwrap();
    let tree = prepare_automatic_file_resolution(local, incoming, &review, "Conflict copy", parent)
        .unwrap();
    let retained = retain_reviewed_merge(tree, local, incoming).unwrap();
    prove_additive_resolution(retained)
        .unwrap()
        .into_validated_addition("Conflict copy")
        .unwrap()
}

fn reopen(history: ValidatedGitHistory) -> (tempfile::TempDir, ContentStore) {
    let workspace = tempfile::tempdir().unwrap();
    let root = Dir::open_ambient_dir(workspace.path(), ambient_authority()).unwrap();
    root.create_dir(".situate").unwrap();
    restore_history(
        history,
        &root,
        &root.open_dir(".situate").unwrap(),
        ".situate",
    )
    .unwrap();
    let reader = ContentStore::open(workspace.path()).unwrap();
    (workspace, reader)
}

#[test]
fn authenticated_manifest_and_release_style_write_preserve_both_source_histories() {
    let (mut local, mut incoming, _) = diverged(&[("notes.md", b"base")]);
    let task = "83901d28-121a-4f08-a0c5-406aad7c7c17";
    let other = "4c966a4e-3d23-4d5e-b96b-7b9a90911948";
    let markdown = |text| {
        format!(
            "---\nsituate-id: {task}\n---\n- [ ] {text} <!-- situate-task-id: {task} -->\n- [ ] Other <!-- situate-task-id: {other} -->\n[Self](situate:{task}) [Other](situate:{other})\n"
        )
    };
    let local_text = markdown("Local");
    let incoming_text = markdown("Incoming");
    let local_tip = local.observe(&[("notes.md", local_text.as_bytes())]);
    let origin = incoming.observe(&[("notes.md", incoming_text.as_bytes())]);
    plan(&local, &incoming);
    let staging = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let staged = resolve(&local.repo, &incoming.repo, staging.path());
    let roots = staged.roots().clone();
    let evidence = staged.resolved_addition(roots.active).unwrap().clone();
    assert_eq!(
        roots,
        *resolve(&local.repo, &incoming.repo, staging.path()).roots()
    );
    let copy = &evidence.copies[0];
    let repo = Repository::open_bare(staged.path()).unwrap();
    let blobs = evidence.copy_blobs(&repo, copy).unwrap();
    let side = repo.find_commit(roots.retained[0].1).unwrap();
    let legacy = side
        .message()
        .unwrap()
        .replace(",\"identity_projection\":\"task-ids-v1\"", "");
    let unsupported = Witness::read(&legacy, roots.active).unwrap();
    assert!(
        unsupported
            .verify(&repo, local_tip, origin, side.tree_id(), roots.active)
            .is_err()
    );
    assert_ne!(blobs.source_blob, blobs.copy_blob);
    assert_eq!(blobs.identities.len(), 2);
    let first = &blobs.identities[task];
    let second = &blobs.identities[other];
    assert_ne!(first, second);
    for id in [first, second] {
        assert_ne!(id, task);
        assert_ne!(id, other);
        assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 8);
    }
    let expected_copy = incoming_text
        .replace(&format!("id: {task} -->"), &format!("id: {first} -->"))
        .replace(&format!("(situate:{task})"), &format!("(situate:{first})"))
        .replace(other, second);
    assert_eq!(
        repo.find_blob(blobs.source_blob).unwrap().content(),
        incoming_text.as_bytes()
    );
    let (workspace, mut writer) = reopen(staged);
    let text = writer.read_text("notes.md").unwrap();
    assert_eq!(text.text, local_text);
    let edited = local_text.replace("Local", "Written by an ordinary writer");
    writer.save("notes.md", &text, &edited).unwrap();
    drop(writer);
    let writer = ContentStore::open(workspace.path()).unwrap();
    assert_eq!(
        writer
            .resolved_additions_for_references()
            .unwrap()
            .get(&roots.active),
        Some(&evidence)
    );
    assert_eq!(writer.read_text("notes.md").unwrap().text, edited);
    assert_eq!(
        writer.read_text("notes (Conflict copy).md").unwrap().text,
        expected_copy
    );
    for (revision, bytes) in [
        (local_tip, local_text.as_bytes()),
        (origin, incoming_text.as_bytes()),
    ] {
        assert_eq!(
            writer
                .read_revision("notes.md", &revision.to_string())
                .unwrap(),
            bytes
        );
    }
    let capture = writer
        .capture_git_history(workspace.path(), staging.path(), LIMIT)
        .unwrap();
    assert_ne!(capture.roots.active, roots.active);
    assert_eq!(capture.roots.retained, roots.retained);
    let authenticated = publish(capture, staging.path());
    assert_eq!(
        authenticated.resolved_addition(roots.active),
        Some(&evidence)
    );
    let repo = Repository::open_bare(authenticated.path()).unwrap();
    let received = authenticated
        .resolved_addition(roots.active)
        .unwrap()
        .copy_blobs(&repo, copy)
        .unwrap();
    assert_eq!(received.identities, blobs.identities);
    assert_eq!(received.source_blob, blobs.source_blob);
    assert_eq!(received.copy_blob, blobs.copy_blob);
    assert_eq!(
        repo.find_blob(received.copy_blob).unwrap().content(),
        expected_copy.as_bytes()
    );
    let mut tip = repo.head().unwrap().peel_to_commit().unwrap();
    while tip.id() != roots.active {
        assert_eq!(tip.parent_count(), 1);
        Envelope::read(&tip).unwrap();
        tip = tip.parent(0).unwrap();
    }
    assert!(repo.find_commit(origin).is_ok());
    assert_eq!(repo.references().unwrap().count(), 2);
}

#[test]
fn authenticated_projection_replays_only_same_lineage_writes_from_two_branch_saves() {
    let (fixture, _, base) = diverged(&[
        (".situate/working-method.md", b"# Working method\n"),
        ("notes/plan.md", b"first\ncommon\ncommon\nlast\n"),
        ("theirs.md", b"incoming base"),
        ("ours.md", b"local base"),
    ]);
    let staging = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let branch = |notes, path, text| {
        let capture = export_projected_history(
            &fixture.repo,
            GitHistoryRoots {
                active: base,
                retained: vec![],
            },
            staging.path(),
            LIMIT,
        )
        .unwrap();
        let (workspace, mut writer) =
            reopen(stage_projected_addition(capture, staging.path(), LIMIT).unwrap());
        for (path, text) in [("notes/plan.md", notes), (path, text)] {
            let before = writer.read_text(path).unwrap();
            writer.save(path, &before, text).unwrap();
        }
        let capture = writer
            .capture_git_history(workspace.path(), staging.path(), LIMIT)
            .unwrap();
        stage_projected_addition(capture, staging.path(), LIMIT).unwrap()
    };
    let local_text = "left\ncommon\ncommon\nlast\n";
    let incoming_text = "first\ncommon\ncommon\nright\n";
    let local = branch(local_text, "ours.md", "local change");
    let incoming = branch(incoming_text, "theirs.md", "incoming change");
    let [local_tip, incoming_tip] = [local.roots().active, incoming.roots().active];
    let left = Repository::open_bare(local.path()).unwrap();
    let right = Repository::open_bare(incoming.path()).unwrap();
    let review =
        crate::content::sync_conflicts::plan_conflicts(&left, local_tip, &right, incoming_tip)
            .unwrap();
    assert!(!review.requires_review(), "{review:#?}");
    let resolve = || {
        let staged = prepare_automatic_file_resolution(
            &left,
            &right,
            &review,
            "Conflict copy",
            staging.path(),
        )
        .unwrap();
        let retained = retain_reviewed_merge(staged, &left, &right).unwrap();
        prove_automatic_resolution(retained)
            .unwrap()
            .into_validated_addition("Conflict copy")
            .unwrap()
    };
    let projected = resolve();
    let roots = projected.roots().clone();
    assert_eq!(roots, *resolve().roots());
    let repo = Repository::open_bare(projected.path()).unwrap();
    let projection = repo.find_commit(roots.active).unwrap();
    assert_eq!(
        completed_with_budget(&repo, &projection, &mut 100_000).unwrap(),
        Some(Operation::Write {
            path: "theirs.md".into()
        })
    );
    let merged = projection.parent(0).unwrap().parent(0).unwrap();
    assert_eq!(
        completed_with_budget(&repo, &merged, &mut 100_000).unwrap(),
        Some(Operation::Write {
            path: "notes/plan.md".into()
        })
    );
    assert_eq!(merged.parent(0).unwrap().parent_id(0).unwrap(), local_tip);
    let side = repo.find_commit(roots.retained[0].1).unwrap();
    assert_eq!(
        side.parent_ids().collect::<Vec<_>>(),
        [local_tip, incoming_tip]
    );
    let message = side.message().unwrap();
    let legacy = message.replace(
        ",\"writes\":[\"notes/plan.md\",\"ours.md\",\"theirs.md\"]",
        "",
    );
    assert_ne!(legacy, message);
    assert!(
        Witness::read(&legacy, roots.active)
            .unwrap()
            .verify(&repo, local_tip, incoming_tip, side.tree_id(), roots.active)
            .is_err()
    );
    let unsorted = message.replace(
        "[\"notes/plan.md\",\"ours.md\",\"theirs.md\"]",
        "[\"ours.md\",\"notes/plan.md\",\"theirs.md\"]",
    );
    assert!(Witness::read(&unsorted, roots.active).is_err());

    let capture = export_projected_history(&repo, roots.clone(), staging.path(), LIMIT).unwrap();
    let received = publish(capture, staging.path());
    let evidence = received.resolved_addition(roots.active).unwrap();
    assert!(evidence.copies.is_empty());
    assert_eq!(evidence.writes, ["notes/plan.md", "ours.md", "theirs.md"]);
    let (_workspace, mut writer) = reopen(received);
    let note = writer.read_text("notes/plan.md").unwrap();
    assert_eq!(note.text, "left\ncommon\ncommon\nright\n");
    assert_eq!(writer.read_text("ours.md").unwrap().text, "local change");
    assert_eq!(
        writer.read_text("theirs.md").unwrap().text,
        "incoming change"
    );
    writer
        .save("notes/plan.md", &note, "subsequent edit")
        .unwrap();
    assert_eq!(
        writer
            .resolve_reference_path(&anchor("notes/plan.md", local_tip))
            .unwrap()
            .as_deref(),
        Some("notes/plan.md")
    );
    for (revision, bytes) in [(local_tip, local_text), (incoming_tip, incoming_text)] {
        assert_eq!(
            writer
                .read_revision("notes/plan.md", &revision.to_string())
                .unwrap(),
            bytes.as_bytes()
        );
    }
}

#[test]
fn a_later_resolution_retains_a_witness_from_its_incoming_lineage() {
    let (mut local, mut incoming, _) = diverged(&[("notes.md", b"base")]);
    let (mut third, mut unused, _) = diverged(&[("notes.md", b"base")]);
    local.observe(&[("notes.md", b"local")]);
    incoming.observe(&[("notes.md", b"incoming")]);
    third.observe(&[("notes.md", b"third")]);
    unused.observe(&[("notes.md", b"unused")]);
    plan(&local, &incoming);
    plan(&third, &unused);
    let staging = tempfile::tempdir().unwrap();
    let first = resolve(&local.repo, &incoming.repo, staging.path());
    let first_projection = first.roots().active;
    let repo = Repository::open_bare(first.path()).unwrap();
    let second = resolve(&third.repo, &repo, staging.path());
    assert_eq!(second.roots().retained.len(), 2);
    assert!(second.roots().retained.contains(&first.roots().retained[0]));
    assert_eq!(
        second.resolved_addition(first_projection),
        first.resolved_addition(first_projection)
    );
    assert_eq!(
        second
            .resolved_addition(second.roots().active)
            .unwrap()
            .incoming_source,
        first_projection
    );
}

#[test]
fn rejects_malformed_retention_even_when_objects_are_locally_readable() {
    let (mut local, mut incoming, _) = diverged(&[("notes.md", b"base")]);
    let local_tip = local.observe(&[("notes.md", b"local")]);
    let incoming_tip = incoming.observe(&[("notes.md", b"incoming")]);
    plan(&local, &incoming);
    let staging = tempfile::tempdir().unwrap();
    let staged = resolve(&local.repo, &incoming.repo, staging.path());
    let repo = Repository::open_bare(staged.path()).unwrap();
    let roots = staged.roots();
    let witness = repo.find_commit(roots.retained[0].1).unwrap();
    let primary = repo.find_commit(local_tip).unwrap();
    let source = repo.find_commit(incoming_tip).unwrap();
    let projected = repo.find_commit(roots.active).unwrap();
    let message = witness.message().unwrap();
    let tree = witness.tree().unwrap();
    let signature = witness.author();
    let commit = |message: &str, tree: &Tree<'_>, parents: &[&Commit<'_>]| {
        repo.commit(None, &signature, &signature, message, tree, parents)
            .unwrap()
    };
    let reject_target = |label, oid| {
        let mut roots = roots.clone();
        roots.retained[0].1 = oid;
        assert!(
            export_projected_history(&repo, roots, staging.path(), LIMIT).is_err(),
            "{label}"
        );
    };
    reject_target("one parent", commit(message, &tree, &[&primary]));
    reject_target(
        "three parents",
        commit(message, &tree, &[&primary, &source, &projected]),
    );
    reject_target(
        "wrong predecessor",
        commit(message, &tree, &[&source, &primary]),
    );
    reject_target(
        "different tree",
        commit(message, &source.tree().unwrap(), &[&primary, &source]),
    );
    reject_target(
        "wrong copy mapping",
        commit(
            &message.replace("Conflict copy).md", "Spoof copy).md"),
            &tree,
            &[&primary, &source],
        ),
    );
    reject_target(
        "spoofed source",
        commit(message, &tree, &[&primary, &source.parent(0).unwrap()]),
    );
    let after_projection = record(
        &repo,
        &signature,
        &projected,
        &tree,
        "native.history.externalChanges",
        Fact::Observation,
    )
    .unwrap();
    reject_target(
        "cyclic resolution scope",
        commit(
            message,
            &tree,
            &[&primary, &repo.find_commit(after_projection).unwrap()],
        ),
    );
    let mut alias = roots.clone();
    alias.retained[0].0 =
        format!("refs/situate/sync/resolved-additions/{after_projection}").into_bytes();
    alias.active = after_projection;
    assert!(export_projected_history(&repo, alias, staging.path(), LIMIT).is_err());
    let mut unreachable = roots.clone();
    unreachable.active = primary.id();
    assert!(export_projected_history(&repo, unreachable, staging.path(), LIMIT).is_err());
    let mut nonlinear = roots.clone();
    nonlinear.active = witness.id();
    assert!(export_projected_history(&repo, nonlinear, staging.path(), LIMIT).is_err());
    let mut old = roots.clone();
    old.retained[0].0 = format!("refs/situate/sync/merges/{}", witness.id()).into_bytes();
    assert!(!allows_retained_ref(&old.retained[0].0));
    assert!(export_projected_history(&repo, old, staging.path(), LIMIT).is_err());
}
