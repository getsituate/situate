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
        io::{self, Write},
        num::NonZeroU64,
        os::fd::AsRawFd,
        path::Path,
    };

    use flate2::{Compression, write::ZlibEncoder};
    use ring::signature::Ed25519KeyPair;
    use sha1collisiondetection::Sha1CD;
    use sha2::{Digest, Sha256};
    use situate_core::sync_pack::{
        PackPreflight, PackPreflightLimits, preflight_authenticated_pack_isolated,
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
    const POLICY: ManifestPolicy<'static> = ManifestPolicy {
        max_manifest_bytes: 4096,
        max_retained_refs: 0,
        max_ref_name_bytes: 0,
        max_payload_bytes: 4096,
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
        let stage = tempfile::tempdir().unwrap();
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
        assert_eq!(unsafe { libc::close(fd) }, 0);
        assert!(fs::read_dir(stage.path()).unwrap().next().is_none());
        println!("Isolated authenticated pack preflight passed");
    }

    fn authenticate(bytes: &[u8], stage: &Path) -> AuthenticatedPack {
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
            active: [5; 20],
            retained: vec![],
            packs: vec![Payload {
                byte_length: bytes.len() as u64,
                digest: Sha256::digest(bytes).into(),
                chunks: vec![Chunk {
                    origin: REVISION,
                    unit: unit.reference,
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
            .assemble(Descriptor::Pack(0), stage, 4096, |_| {
                Ok(unit.bytes.as_slice())
            })
            .unwrap();
        inventory.open_assembled_pack(0, pack).unwrap()
    }

    fn fixture(name: &str) -> Vec<u8> {
        let encoded =
            include_str!("../../../../services/sync/protocol/tests/vectors/manifest_v1.txt")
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
