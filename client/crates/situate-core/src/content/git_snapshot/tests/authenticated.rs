use crate::{
    sync_git_snapshot::{
        CapturedGitHistory, GitHistoryRoots, ValidatedGitHistory, allows_retained_ref,
        stage_authenticated_history, workspace,
    },
    sync_pack::NETWORK_PREFLIGHT_CAPS,
};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_sync_protocol::{
    EntryBody, Head, RecoveryRecord, Scope, SignedEntry, Transition, UnitPosition, VerifiedLog,
    assembly::{AuthenticatedInventory, Descriptor},
    manifest::{Chunk, Manifest, ManifestPolicy, Payload, RetainedRoot},
    seal,
};
use std::{io::Read, num::NonZeroU64, os::unix::fs::PermissionsExt, path::Path};

const LIMIT: u64 = NETWORK_PREFLIGHT_CAPS.pack_bytes;

pub(super) fn receive(capture: CapturedGitHistory, stage: &Path) -> ValidatedGitHistory {
    let input = workspace::WorkspaceCapture {
        roots: capture.roots,
        packs: vec![capture.pack],
    };
    let (roots, _, mut packs) = publish(&mut genesis(), input, stage, Vec::new(), false);
    let _decoder = crate::sync_pack::decode_fixture();
    stage_authenticated_history(packs.pop().unwrap(), &roots, NETWORK_PREFLIGHT_CAPS, stage)
        .unwrap()
}

fn genesis() -> VerifiedLog {
    VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap()
}

fn publish(
    log: &mut VerifiedLog,
    capture: workspace::WorkspaceCapture,
    stage: &Path,
    mut packs: Vec<Payload>,
    git: bool,
) -> (
    GitHistoryRoots,
    Manifest,
    Vec<situate_sync_protocol::AuthenticatedPack>,
) {
    std::fs::set_permissions(stage, std::fs::Permissions::from_mode(0o700)).unwrap();
    let workspace::WorkspaceCapture {
        roots,
        packs: fresh,
    } = capture;
    let epoch = NonZeroU64::MIN;
    let key = [9; 32];
    let counter = NonZeroU64::new(log.tip().0 + 1).unwrap();
    let revision = [10 + counter.get() as u8; 32];
    let start = packs.len();
    let mut ciphertext = std::collections::BTreeMap::new();
    for mut pack in fresh {
        let mut bytes = Vec::new();
        pack.read_to_end(&mut bytes).unwrap();
        let mut chunks = Vec::new();
        for (i, body) in bytes.chunks(4 << 20).enumerate() {
            let unit = seal(
                log.scope(),
                epoch,
                &key,
                revision,
                UnitPosition::Payload(i as u64),
                body,
            )
            .unwrap();
            chunks.push(Chunk {
                origin: revision,
                unit: unit.reference,
                segment: None,
            });
            ciphertext.insert(unit.reference.id, unit.bytes);
        }
        packs.push(Payload {
            byte_length: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
            chunks,
        });
    }
    let manifest = Manifest {
        revision,
        parent: log.head().map(Head::revision),
        active: roots.active.as_bytes().try_into().unwrap(),
        retained: roots
            .retained
            .iter()
            .map(|(name, oid)| RetainedRoot {
                name: name.clone(),
                commit: oid.as_bytes().try_into().unwrap(),
            })
            .collect(),
        packs,
        exports: vec![],
    };
    let policy = ManifestPolicy {
        max_manifest_bytes: situate_sync_protocol::MAX_UNIT_BYTES,
        max_retained_refs: 8,
        max_ref_name_bytes: 128,
        max_payload_bytes: crate::sync_pack::WORKSPACE_STORAGE_BYTES,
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
    let mut units: Vec<_> = manifest
        .packs
        .iter()
        .flat_map(|p| p.chunks.iter().map(|c| c.unit))
        .collect();
    units.sort_unstable_by_key(|u| u.id);
    let mut head = Head::new(revision, sealed.reference, units).unwrap();
    if git {
        head = head
            .with_git_range(log.head().and_then(Head::git_target), manifest.active)
            .unwrap();
    }
    let publication = EntryBody {
        actor: log.creator().device,
        operation: revision,
        transition: Transition::Publication {
            counter,
            previous: log.tip().1,
            head,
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
    let packs = (start..manifest.packs.len())
        .map(|index| {
            let pack = inventory
                .assemble(Descriptor::Pack(index), stage, LIMIT, |unit| {
                    Ok(ciphertext[&unit.id].as_slice())
                })
                .unwrap();
            inventory.open_assembled_pack(index, pack).unwrap()
        })
        .collect();
    (received, manifest, packs)
}

mod workspace_tests;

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
