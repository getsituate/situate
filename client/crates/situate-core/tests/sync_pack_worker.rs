use std::process::ExitCode;

use situate_core::sync_pack::run_pack_preflight_worker;

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some("--situate-pack-preflight-v1".as_ref()) {
        macos::assert_no_inherited_state();
    }
    if let Some(code) = run_pack_preflight_worker() {
        return code;
    }
    #[cfg(target_os = "macos")]
    macos::verify();
    ExitCode::SUCCESS
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        fs,
        io::{self, Read, Write},
        num::NonZeroU64,
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
        path::Path,
    };

    use flate2::{Compression, write::ZlibEncoder};
    use ring::signature::Ed25519KeyPair;
    use sha1collisiondetection::Sha1CD;
    use sha2::{Digest, Sha256};
    use situate_core::sync_pack::{
        PackObjectKind, PackPreflight, PackPreflightLimits, decode_authenticated_pack,
        export_commits, materialize_decoded_pack, preflight_authenticated_pack_isolated,
        preflight_ordinary_pack,
    };
    use situate_sync_protocol::{
        AuthenticatedPack, EntryBody, Head, RecoveryRecord, Scope, SignedEntry, Transition,
        UnitPosition, VerifiedLog,
        assembly::{AuthenticatedInventory, Descriptor},
        manifest::{Chunk, Manifest, ManifestPolicy, Payload},
        seal,
    };

    const SENTINEL_FD: libc::c_int = 197;
    const EPOCH: NonZeroU64 = NonZeroU64::MIN;
    const KEY: [u8; 32] = [9; 32];
    const REVISION: [u8; 32] = [10; 32];
    const TEST_PACK_LIMIT: u64 = 16 * 1024;
    const POLICY: ManifestPolicy<'static> = ManifestPolicy {
        max_manifest_bytes: 4096,
        max_retained_refs: 0,
        max_ref_name_bytes: 0,
        max_payload_bytes: TEST_PACK_LIMIT,
        allows_retained_ref: &|_| false,
        supported_exports: &[],
    };

    pub(super) fn assert_no_inherited_state() {
        assert_eq!(std::env::current_dir().unwrap(), Path::new("/"));
        // CoreFoundation may synthesize its text encoding setting at startup.
        assert!(std::env::vars_os().all(|(key, _)| key == "__CF_USER_TEXT_ENCODING"));
        assert_eq!(unsafe { libc::fcntl(SENTINEL_FD, libc::F_GETFD) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
    }

    pub(super) fn verify() {
        let installed = std::env::current_exe().unwrap().canonicalize().unwrap();
        let stage = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let secret = tempfile::tempfile_in(stage.path()).unwrap();
        let fd = unsafe { libc::fcntl(secret.as_raw_fd(), libc::F_DUPFD, SENTINEL_FD) };
        assert_eq!(fd, SENTINEL_FD);
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC,
            0
        );
        let mut bytes = b"PACK\0\0\0\x02\0\0\0\x01\x35".to_vec();
        let mut compressed = ZlibEncoder::new(Vec::new(), Compression::default());
        compressed.write_all(b"notes").unwrap();
        bytes.extend(compressed.finish().unwrap());
        let mut checksum = Sha1CD::default();
        checksum.update(&bytes);
        bytes.extend(checksum.finalize_cd().unwrap());
        let limits = PackPreflightLimits {
            pack_bytes: bytes.len() as u64,
            objects: 1,
            inflated_bytes: 5,
            object_bytes: 5,
        };
        let run = |path, data, limits| {
            preflight_authenticated_pack_isolated(authenticate(data, stage.path()), limits, path)
        };
        assert_eq!(
            run(&installed, &bytes, limits).unwrap(),
            PackPreflight {
                objects: 1,
                inflated_bytes: 5
            }
        );
        for (lower, kind) in [
            (
                PackPreflightLimits {
                    pack_bytes: limits.pack_bytes - 1,
                    ..limits
                },
                io::ErrorKind::FileTooLarge,
            ),
            (
                PackPreflightLimits {
                    objects: 0,
                    ..limits
                },
                io::ErrorKind::FileTooLarge,
            ),
            (
                PackPreflightLimits {
                    object_bytes: 4,
                    ..limits
                },
                io::ErrorKind::FileTooLarge,
            ),
            (
                PackPreflightLimits {
                    inflated_bytes: 4,
                    ..limits
                },
                io::ErrorKind::FileTooLarge,
            ),
        ] {
            assert_eq!(run(&installed, &bytes, lower).unwrap_err().kind(), kind);
            assert_eq!(
                decode_authenticated_pack(authenticate(&bytes, stage.path()), lower, stage.path())
                    .unwrap_err()
                    .kind(),
                kind
            );
        }
        assert_eq!(
            run(Path::new("/usr/bin/true"), &bytes, limits)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            run(Path::new("sync_pack_worker"), &bytes, limits)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let link = stage.path().join("worker-link");
        std::os::unix::fs::symlink(&installed, &link).unwrap();
        assert_eq!(
            run(&link, &bytes, limits).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_file(&link).unwrap();

        let mut unsupported = bytes.clone();
        unsupported[7] = 3;
        assert_eq!(
            run(&installed, &unsupported, limits).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut delta = bytes.clone();
        delta[12] = 0x65;
        assert_eq!(
            run(&installed, &delta, limits).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut corrupt = bytes.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        for invalid in [&unsupported, &delta, &corrupt] {
            assert_eq!(
                decode_authenticated_pack(
                    authenticate(invalid, stage.path()),
                    limits,
                    stage.path()
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::InvalidData
            );
            assert!(fs::read_dir(stage.path()).unwrap().next().is_none());
        }
        assert_eq!(unsafe { libc::close(fd) }, 0);
        assert!(fs::read_dir(stage.path()).unwrap().next().is_none());
        verify_export_round_trip(stage.path());
        verify_snapshot_round_trip(stage.path());
        verify_history_extension(stage.path());
        println!("Authenticated pack preflight, decode and bare repository round trips passed");
    }

    fn verify_export_round_trip(stage: &Path) {
        let source = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init_bare(source.path()).unwrap();
        let blob = repository.blob(b"notes").unwrap();
        let mut tree = repository.treebuilder(None).unwrap();
        tree.insert("note.md", blob, 0o100644).unwrap();
        let tree = repository.find_tree(tree.write().unwrap()).unwrap();
        let signature =
            git2::Signature::new("Test", "test@example.invalid", &git2::Time::new(1, 0)).unwrap();
        let commit = repository
            .commit(None, &signature, &signature, "Fixture", &tree, &[])
            .unwrap();
        let odb = repository.odb().unwrap();
        let mut expected = [
            (commit, PackObjectKind::Commit),
            (tree.id(), PackObjectKind::Tree),
            (blob, PackObjectKind::Blob),
        ]
        .into_iter()
        .map(|(id, kind)| {
            (
                id.as_bytes().try_into().unwrap(),
                (kind, odb.read(id).unwrap().data().to_vec()),
            )
        })
        .collect::<std::collections::BTreeMap<[u8; 20], _>>();
        let object_bytes = expected
            .values()
            .map(|(_, data)| data.len() as u64)
            .max()
            .unwrap();
        let inflated_bytes = expected.values().map(|(_, data)| data.len() as u64).sum();
        let mut bytes = Vec::new();
        export_commits(&repository, source.path(), &[commit], stage, 4096)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let limits = PackPreflightLimits {
            pack_bytes: bytes.len() as u64,
            objects: 3,
            object_bytes,
            inflated_bytes,
        };
        let root = commit.as_bytes().try_into().unwrap();
        let decode = || {
            decode_authenticated_pack(authenticate_with_root(&bytes, stage, root), limits, stage)
        };
        let mut decoded = decode().unwrap();
        assert_eq!(decoded.object_count(), 3);
        assert_eq!(decoded.inflated_bytes(), inflated_bytes);
        assert_eq!(decode().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(fs::read_dir(stage).unwrap().next().is_none());
        for ordinal in (0..3).rev() {
            let mut object = decoded.object(ordinal).unwrap().unwrap();
            let (kind, body) = expected.remove(&object.id()).unwrap();
            assert_eq!(object.kind(), kind);
            assert_eq!(object.byte_length(), body.len() as u64);
            let mut actual = Vec::new();
            object.read_to_end(&mut actual).unwrap();
            assert_eq!(actual, body);
        }
        assert!(expected.is_empty());
        assert!(decoded.object(3).unwrap().is_none());
        let staged = materialize_decoded_pack(decoded, &[root], stage).unwrap();
        let staged_path = staged.path().to_owned();
        {
            let bare = git2::Repository::open_bare(staged.path()).unwrap();
            assert!(bare.is_bare());
            assert!(bare.references().unwrap().next().is_none());
            assert!(bare.head().is_err());
            let imported = bare.find_commit(commit).unwrap();
            assert_eq!(imported.tree_id(), tree.id());
            assert_eq!(
                imported.tree().unwrap().get_name("note.md").unwrap().id(),
                blob
            );
            assert_eq!(bare.find_blob(blob).unwrap().content(), b"notes");
        }
        assert_eq!(
            materialize_decoded_pack(decode().unwrap(), &[root], stage)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(staged);
        assert!(!staged_path.exists());
        for payload in [b"extra", b"notes"] {
            let mut augmented = bytes[..bytes.len() - 20].to_vec();
            augmented[8..12].copy_from_slice(&4u32.to_be_bytes());
            augmented.push(0x35);
            let mut compressed = ZlibEncoder::new(Vec::new(), Compression::default());
            compressed.write_all(payload).unwrap();
            augmented.extend(compressed.finish().unwrap());
            let mut checksum = Sha1CD::default();
            checksum.update(&augmented);
            augmented.extend(checksum.finalize_cd().unwrap());
            let decoded = decode_authenticated_pack(
                authenticate_with_root(&augmented, stage, root),
                PackPreflightLimits {
                    pack_bytes: augmented.len() as u64,
                    objects: 4,
                    inflated_bytes: inflated_bytes + 5,
                    ..limits
                },
                stage,
            )
            .unwrap();
            assert_eq!(
                materialize_decoded_pack(decoded, &[root], stage)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
            assert!(fs::read_dir(stage).unwrap().next().is_none());
        }
        for invalid in [[1; 20], blob.as_bytes().try_into().unwrap()] {
            assert_eq!(
                materialize_decoded_pack(decode().unwrap(), &[invalid], stage)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
            assert!(fs::read_dir(stage).unwrap().next().is_none());
        }
        let unrelated = tempfile::tempdir().unwrap();
        let preserved = unrelated.path().join("preserved");
        fs::write(&preserved, b"unrelated").unwrap();
        std::os::unix::fs::symlink(unrelated.path(), &staged_path).unwrap();
        assert_eq!(
            materialize_decoded_pack(decode().unwrap(), &[root], stage)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(&preserved).unwrap(), b"unrelated");
        fs::remove_file(&staged_path).unwrap();
        fs::create_dir(&staged_path).unwrap();
        fs::set_permissions(&staged_path, fs::Permissions::from_mode(0o700)).unwrap();
        let interrupted = staged_path.join("partial");
        fs::write(&interrupted, b"unfinished stage").unwrap();
        let staged = materialize_decoded_pack(decode().unwrap(), &[root], stage).unwrap();
        assert!(!interrupted.exists());
        drop(staged);
        assert!(fs::read_dir(stage).unwrap().next().is_none());
    }

    fn verify_snapshot_round_trip(stage: &Path) {
        let source = tempfile::tempdir().unwrap();
        fs::create_dir(source.path().join(".situate")).unwrap();
        fs::write(
            source.path().join(".situate/working-method.md"),
            b"Keep the most recent review notes.",
        )
        .unwrap();
        let note = "note.md";
        let common = "Weekly planning notes and shared context.\n".repeat(256);
        let versions: Vec<_> = (0..6)
            .map(|version| format!("{common}Revision {version}\n"))
            .collect();
        fs::write(source.path().join(note), &versions[0]).unwrap();
        let mut store = situate_core::content::ContentStore::open(source.path()).unwrap();
        for version in &versions[1..] {
            let base = store.read_text(note).unwrap();
            store.save(note, &base, version).unwrap();
        }
        let capture = || {
            let captured = store
                .capture_git_history(source.path(), stage, TEST_PACK_LIMIT)
                .unwrap();
            let mut bytes = Vec::new();
            let mut pack = captured.pack;
            pack.read_to_end(&mut bytes).unwrap();
            (captured.roots.active, bytes)
        };
        let (active, bytes) = capture();
        assert_eq!(capture(), (active, bytes.clone()));
        let limits = PackPreflightLimits {
            pack_bytes: bytes.len() as u64,
            objects: 32,
            object_bytes: 32 * 1024,
            inflated_bytes: 256 * 1024,
        };
        preflight_ordinary_pack(bytes.as_slice(), limits).unwrap();
        let root = active.as_bytes().try_into().unwrap();
        let authenticated = authenticate_with_root(&bytes, stage, root);
        let decoded = decode_authenticated_pack(authenticated, limits, stage).unwrap();
        let materialized = materialize_decoded_pack(decoded, &[root], stage).unwrap();
        verify_local_indexes(materialized.path(), 1);
        let repository = git2::Repository::open_bare(materialized.path()).unwrap();
        let mut next = Some(active);
        let mut observed = Vec::<Vec<u8>>::new();
        while let Some(id) = next {
            let commit = repository.find_commit(id).unwrap();
            let tree = commit.tree().unwrap();
            let entry = tree.get_name(note).unwrap();
            let blob = repository.find_blob(entry.id()).unwrap();
            if observed.last().is_none_or(|prior| prior != blob.content()) {
                observed.push(blob.content().to_vec());
            }
            next = commit.parent_ids().next();
        }
        assert_eq!(
            observed,
            versions
                .into_iter()
                .rev()
                .map(String::into_bytes)
                .collect::<Vec<_>>()
        );
        assert!(repository.references().unwrap().next().is_none());
    }

    fn verify_local_indexes(root: &Path, expected: usize) {
        let objects = root.join("objects");
        assert_eq!(fs::read_dir(&objects).unwrap().count(), 1);
        let packs = objects.join("pack");
        assert_eq!(fs::read_dir(&packs).unwrap().count(), expected * 2);
        // Rebuild independently to check offsets, CRCs, fanout and both trailers.
        let rebuilt = tempfile::tempdir().unwrap();
        let mut count = 0;
        for entry in fs::read_dir(&packs).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().unwrap() != "pack" {
                continue;
            }
            let mut indexer = git2::Indexer::new(None, rebuilt.path(), 0o600, false).unwrap();
            indexer.write_all(&fs::read(&path).unwrap()).unwrap();
            indexer.commit().unwrap();
            let index = path.with_extension("idx");
            assert_eq!(
                fs::read(&index).unwrap(),
                fs::read(rebuilt.path().join(index.file_name().unwrap())).unwrap()
            );
            count += 1;
        }
        assert_eq!(count, expected);
    }

    fn verify_history_extension(stage: &Path) {
        use situate_core::{
            content::{ContentStore, GitPackExtension},
            sync_git_snapshot::{extend_authenticated_history, stage_authenticated_history},
        };
        let source = tempfile::tempdir().unwrap();
        fs::create_dir(source.path().join(".situate")).unwrap();
        fs::write(source.path().join("note.md"), "previous note").unwrap();
        let mut store = ContentStore::open(source.path()).unwrap();
        let base = store
            .capture_git_history(source.path(), stage, TEST_PACK_LIMIT)
            .unwrap();
        let root = base.roots.active.as_bytes().try_into().unwrap();
        let mut before = Vec::new();
        base.pack
            .take(TEST_PACK_LIMIT)
            .read_to_end(&mut before)
            .unwrap();
        let rev = store.read_text("note.md").unwrap();
        store.save("note.md", &rev, "updated note").unwrap();
        let selection = store.select_git_history(source.path(), stage).unwrap();
        let GitPackExtension::AddedObjects(mut added) = selection
            .export_after(&base.roots, TEST_PACK_LIMIT)
            .unwrap()
        else {
            panic!("a new revision requires an ordinary pack suffix");
        };
        let mut after = Vec::new();
        added.read_to_end(&mut after).unwrap();
        let active = selection.roots().active.as_bytes().try_into().unwrap();
        let limits = PackPreflightLimits {
            pack_bytes: (before.len() + after.len()) as u64,
            objects: 32,
            object_bytes: 32 * 1024,
            inflated_bytes: 256 * 1024,
        };
        let basis = || {
            stage_authenticated_history(
                authenticate_with_root(&before, stage, root),
                &base.roots,
                limits,
                stage,
            )
            .unwrap()
        };
        let extend = |basis, limits| {
            extend_authenticated_history(
                basis,
                vec![authenticate_with_root(&after, stage, active)],
                selection.roots(),
                limits,
            )
        };
        assert!(
            extend(
                basis(),
                PackPreflightLimits {
                    pack_bytes: limits.pack_bytes - 1,
                    ..limits
                }
            )
            .is_err()
        );
        let valid = extend(basis(), limits).unwrap();
        verify_local_indexes(valid.path(), 2);
        let repo = git2::Repository::open_bare(valid.path()).unwrap();
        let newest = repo.head().unwrap().peel_to_commit().unwrap();
        assert!(
            repo.graph_descendant_of(newest.id(), base.roots.active)
                .unwrap()
        );
        let id = newest.tree().unwrap().get_name("note.md").unwrap().id();
        assert_eq!(repo.find_blob(id).unwrap().content(), b"updated note");
        drop(valid);
        for extension in ["idx", "pack"] {
            let corrupt = basis();
            let dir = corrupt.path().join("objects/pack");
            let file = fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().unwrap() == extension)
                .unwrap();
            let mut bytes = fs::read(&file).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(file, bytes).unwrap();
            assert!(extend(corrupt, limits).is_err());
        }
        let shadowed = basis();
        let id = base.roots.active.to_string();
        let dir = shadowed.path().join("objects").join(&id[..2]);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(&id[2..]), b"shadow").unwrap();
        assert!(extend(shadowed, limits).is_err());
        let extra = basis();
        fs::write(extra.path().join("objects/pack/extra.idx"), b"extra").unwrap();
        assert!(extend(extra, limits).is_err());
        assert_eq!(
            fs::read(source.path().join("note.md")).unwrap(),
            b"updated note"
        );
    }

    fn authenticate(bytes: &[u8], stage: &Path) -> AuthenticatedPack {
        authenticate_with_root(bytes, stage, [5; 20])
    }

    fn authenticate_with_root(bytes: &[u8], stage: &Path, active: [u8; 20]) -> AuthenticatedPack {
        let mut log = VerifiedLog::from_genesis(
            Scope::decode(&fixture("scope")).unwrap(),
            fixture("genesis_key").try_into().unwrap(),
            &SignedEntry::decode(&fixture("genesis")).unwrap(),
            RecoveryRecord::decode(&fixture("record")).unwrap(),
        )
        .unwrap();
        let unit = seal(
            log.scope(),
            EPOCH,
            &KEY,
            REVISION,
            UnitPosition::Payload(0),
            bytes,
        )
        .unwrap();
        let manifest = Manifest {
            revision: REVISION,
            parent: None,
            active,
            retained: vec![],
            packs: vec![Payload {
                byte_length: bytes.len() as u64,
                digest: Sha256::digest(bytes).into(),
                chunks: vec![Chunk {
                    origin: REVISION,
                    unit: unit.reference,
                    segment: None,
                }],
            }],
            exports: vec![],
        };
        let sealed = seal(
            log.scope(),
            EPOCH,
            &KEY,
            REVISION,
            UnitPosition::Manifest,
            &manifest.encode(&POLICY).unwrap(),
        )
        .unwrap();
        let publication = EntryBody {
            actor: log.creator().device,
            operation: [7; 32],
            transition: Transition::Publication {
                counter: EPOCH,
                previous: log.tip().1,
                head: Head::new(REVISION, sealed.reference, vec![unit.reference]).unwrap(),
            },
        }
        .sign(
            log.scope(),
            &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
        )
        .unwrap();
        log.replay_publication(&publication).unwrap();
        let context = log.manifest_head().unwrap();
        let inventory =
            AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
        let pack = inventory
            .assemble(Descriptor::Pack(0), stage, TEST_PACK_LIMIT, |_| {
                Ok(unit.bytes.as_slice())
            })
            .unwrap();
        inventory.open_assembled_pack(0, pack).unwrap()
    }

    fn fixture(name: &str) -> Vec<u8> {
        let encoded = include_str!(
            "../../../../services/backend/sync-protocol/tests/vectors/manifest_v1.txt"
        )
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find_map(|(key, value)| (key == name).then_some(value))
        .unwrap();
        let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
        assert!(remainder.is_empty());
        pairs
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
}
