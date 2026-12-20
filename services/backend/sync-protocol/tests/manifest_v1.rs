#![cfg(feature = "client")]

use situate_sync_protocol::manifest::{Manifest, ManifestError, ManifestPolicy, RetainedRoot};
use situate_sync_protocol::{
    Error, LogPin, MAX_PAYLOAD_REFS, MAX_UNIT_BYTES, RecoveryRecord, ReturningLog, Scope,
    SignedEntry, VerifiedLog,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/manifest_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("missing vector {name}"));
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty(), "odd-length vector {name}");
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn policy() -> ManifestPolicy<'static> {
    ManifestPolicy {
        max_manifest_bytes: MAX_UNIT_BYTES,
        max_retained_refs: 8,
        max_ref_name_bytes: 64,
        max_payload_bytes: 1024,
        allows_retained_ref: &|name| name.starts_with(b"refs/test/"),
        supported_exports: &[(256, 24)],
    }
}

fn log_at(entries: &[&str]) -> VerifiedLog {
    let mut log = VerifiedLog::from_genesis(
        Scope::decode(&vector("scope")).unwrap(),
        vector("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&vector("genesis")).unwrap(),
        RecoveryRecord::decode(&vector("record")).unwrap(),
    )
    .unwrap();
    for name in entries {
        log.replay_publication(&SignedEntry::decode(&vector(name)).unwrap())
            .unwrap();
    }
    log
}

fn open_head(
    log: &VerifiedLog,
    bytes: &[u8],
    policy: &ManifestPolicy<'_>,
) -> Result<Manifest, ManifestError> {
    Manifest::open_current(
        &log.manifest_head().unwrap(),
        &vector("epoch_key").try_into().unwrap(),
        bytes,
        policy,
    )
}

#[test]
fn opens_exact_manifest_from_verified_head_and_preserves_wire_order() {
    let plaintext = vector("manifest");
    let policy = ManifestPolicy {
        max_manifest_bytes: plaintext.len(),
        max_payload_bytes: 22,
        max_retained_refs: 2,
        ..policy()
    };
    let manifest = open_head(
        &log_at(&["manifest_entry"]),
        &vector("manifest_unit"),
        &policy,
    )
    .unwrap();
    assert_eq!(manifest.revision, [b'R'; 32]);
    assert_eq!(manifest.parent, None);
    assert_eq!(manifest.active, std::array::from_fn(|i| i as u8));
    assert_eq!(manifest.retained[1].name, b"refs/test/\xff");
    assert_eq!(manifest.retained[1].commit, [2; 20]);
    assert!(manifest.packs[0].digest > manifest.packs[1].digest);
    assert_eq!(manifest.packs[0].chunks[0].unit.id, [b'Z'; 32]);
    assert_eq!(manifest.packs[0].chunks[1].unit.id, [b'A'; 32]);
    assert_eq!(
        (manifest.exports[0].format, manifest.exports[0].version),
        (256, 24)
    );
    assert_eq!(manifest.encode(&policy), Ok(plaintext));
}

#[test]
fn a_valid_log_signature_does_not_make_an_inconsistent_inventory_usable() {
    for (entry, unit) in [
        ("missing_ref_entry", "manifest_unit"),
        ("wrong_ref_digest_entry", "manifest_unit"),
        ("wrong_ref_length_entry", "manifest_unit"),
        ("extra_ref_entry", "manifest_unit"),
        ("wrong_revision_entry", "wrong_revision_unit"),
        ("wrong_parent_entry", "wrong_parent_unit"),
    ] {
        assert_eq!(
            open_head(&log_at(&[entry]), &vector(unit), &policy()),
            Err(ManifestError::HeadMismatch),
            "{entry}"
        );
    }
}

#[test]
fn rejects_truncated_modified_or_other_scope_ciphertext() {
    let log = log_at(&["manifest_entry"]);
    let mut bytes = vector("manifest_unit");
    assert_eq!(
        open_head(&log, &bytes[..bytes.len() - 1], &policy()),
        Err(Error::InvalidLength.into())
    );
    assert_eq!(
        open_head(
            &log_at(&["wrong_scope_entry"]),
            &vector("wrong_scope_unit"),
            &policy()
        ),
        Err(Error::Authentication.into())
    );
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(
        open_head(&log, &bytes, &policy()),
        Err(Error::DigestMismatch.into())
    );
}

#[test]
fn returning_replay_can_open_only_after_reaching_the_saved_checkpoint() {
    assert!(log_at(&[]).manifest_head().is_none());
    let pin = LogPin {
        counter: 2,
        hash: vector("fresh_second_hash").try_into().unwrap(),
    };
    let start = || {
        ReturningLog::from_genesis(
            Scope::decode(&vector("scope")).unwrap(),
            vector("genesis_key").try_into().unwrap(),
            pin,
            &SignedEntry::decode(&vector("genesis")).unwrap(),
            RecoveryRecord::decode(&vector("record")).unwrap(),
        )
    };
    let replay = || {
        let mut replay = start().unwrap();
        replay
            .replay_publication(&SignedEntry::decode(&vector("manifest_entry")).unwrap())
            .unwrap();
        replay
    };
    assert!(matches!(replay().finish(), Err(Error::PinNotReached)));
    let mut replay = replay();
    assert_eq!(
        replay.replay_publication(&SignedEntry::decode(&vector("later_entry")).unwrap()),
        Err(Error::PinMismatch)
    );
    replay
        .replay_publication(&SignedEntry::decode(&vector("fresh_second_entry")).unwrap())
        .unwrap();
    let manifest = open_head(
        &replay.finish().unwrap(),
        &vector("fresh_second_unit"),
        &policy(),
    )
    .unwrap();
    assert_eq!(manifest.revision, [b'S'; 32]);
    assert_eq!(manifest.parent, Some([b'R'; 32]));
}

#[test]
fn rejects_a_parent_that_differs_from_the_verified_preceding_revision() {
    let log = log_at(&["manifest_entry", "wrong_second_parent_entry"]);
    assert_eq!(
        open_head(&log, &vector("wrong_second_parent_unit"), &policy()),
        Err(ManifestError::HeadMismatch)
    );
}

#[test]
fn accepts_exact_ancestor_units_but_rejects_relabeling() {
    let log = log_at(&["manifest_entry", "later_entry"]);
    let manifest = open_head(&log, &vector("later_unit"), &policy()).unwrap();
    assert_eq!(manifest.packs[0].chunks[0].origin, [b'R'; 32]);
    let log = log_at(&["manifest_entry", "relabeled_entry"]);
    assert_eq!(
        open_head(&log, &vector("relabeled_unit"), &policy()),
        Err(ManifestError::UnverifiedReuse),
    );
}

#[test]
fn framed_plaintext_cap_is_checked_before_aead_open() {
    let log = log_at(&["wrong_scope_entry"]);
    let bytes = vector("wrong_scope_unit");
    let exact = vector("manifest").len();
    assert_eq!(
        open_head(
            &log,
            &bytes,
            &ManifestPolicy {
                max_manifest_bytes: exact - 1,
                ..policy()
            }
        ),
        Err(ManifestError::LimitExceeded)
    );
    assert_eq!(
        open_head(
            &log,
            &bytes,
            &ManifestPolicy {
                max_manifest_bytes: exact,
                ..policy()
            }
        ),
        Err(Error::Authentication.into())
    );
}

#[test]
fn rejects_noncanonical_partial_and_impossible_plaintext_inventories() {
    use ManifestError::*;

    for (name, err) in [
        ("noncanonical", Error::InvalidCbor.into()),
        ("unknown_git", UnsupportedGitAlgorithm),
        ("short_root", Error::InvalidLength.into()),
        ("long_retained_root", Error::InvalidLength.into()),
        ("unsorted_refs", InvalidRetainedRef),
        ("duplicate_pack", InvalidInventory),
        ("duplicate_export", InvalidInventory),
        ("duplicate_unit", InvalidInventory),
        ("empty_chunks", InvalidInventory),
        ("huge_payload", LimitExceeded),
        ("huge_ref_count", LimitExceeded),
        ("first_reuse", InvalidInventory),
    ] {
        assert_eq!(
            Manifest::decode(&vector(name), &policy()),
            Err(err),
            "{name}"
        );
    }
    let mut bytes = vector("manifest");
    for end in 0..bytes.len() {
        assert!(
            Manifest::decode(&bytes[..end], &policy()).is_err(),
            "prefix {end}"
        );
    }
    bytes.push(0);
    assert_eq!(
        Manifest::decode(&bytes, &policy()),
        Err(Error::InvalidCbor.into())
    );
    assert_eq!(
        Manifest::decode(&vec![0; MAX_UNIT_BYTES], &policy()),
        Err(LimitExceeded)
    );
}

#[test]
fn enforces_caller_limits_and_refuses_unsupported_required_exports() {
    let log = log_at(&["manifest_entry"]);
    let unit = vector("manifest_unit");
    let encoded = vector("manifest");
    let manifest = Manifest::decode(&encoded, &policy()).unwrap();
    for (policy, error) in [
        (
            ManifestPolicy {
                max_manifest_bytes: encoded.len() - 1,
                ..policy()
            },
            ManifestError::LimitExceeded,
        ),
        (
            ManifestPolicy {
                max_payload_bytes: 21,
                ..policy()
            },
            ManifestError::LimitExceeded,
        ),
        (
            ManifestPolicy {
                max_retained_refs: 1,
                ..policy()
            },
            ManifestError::LimitExceeded,
        ),
        (
            ManifestPolicy {
                allows_retained_ref: &|_| false,
                ..policy()
            },
            ManifestError::InvalidRetainedRef,
        ),
        (
            ManifestPolicy {
                supported_exports: &[(256, 23), (257, 24)],
                ..policy()
            },
            ManifestError::UnsupportedExport,
        ),
    ] {
        assert_eq!(open_head(&log, &unit, &policy), Err(error));
        assert_eq!(manifest.encode(&policy), Err(error));
    }
}

#[test]
fn payload_budget_uses_checked_arithmetic() {
    let mut manifest = Manifest::decode(&vector("manifest"), &policy()).unwrap();
    manifest.packs[1].byte_length = u64::MAX;
    let policy = ManifestPolicy {
        max_payload_bytes: u64::MAX,
        ..policy()
    };
    assert_eq!(manifest.encode(&policy), Err(ManifestError::LimitExceeded));
}

#[test]
fn refuses_conflicting_refs_and_excess_chunks_on_encode() {
    let mut manifest = Manifest::decode(&vector("manifest"), &policy()).unwrap();
    let root = manifest.retained[0].clone();
    manifest.retained.insert(
        1,
        RetainedRoot {
            name: b"refs/test/one-other".to_vec(),
            ..root.clone()
        },
    );
    manifest.retained.insert(
        2,
        RetainedRoot {
            name: b"refs/test/one/child".to_vec(),
            ..root
        },
    );
    assert_eq!(
        manifest.encode(&policy()),
        Err(ManifestError::InvalidRetainedRef)
    );
    manifest.retained.clear();
    let pack = &mut manifest.packs[0];
    pack.byte_length = (MAX_PAYLOAD_REFS + 1) as u64;
    pack.chunks.resize(MAX_PAYLOAD_REFS + 1, pack.chunks[0]);
    assert_eq!(
        manifest.encode(&policy()),
        Err(ManifestError::LimitExceeded)
    );
}
