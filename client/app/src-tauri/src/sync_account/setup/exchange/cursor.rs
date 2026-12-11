use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use situate_core::{
    sync_pin::PinScope, sync_portable_plugins::PluginProjection, sync_reconciliation::OwnerStates,
};
use situate_host_macos::fs::{
    SyncBatch, is_private_record, nonblocking_file_options, private_dir_builder,
};
use situate_sync_protocol::{Digest, Head, Id, SignedEntry, Transition};
use std::os::unix::fs::MetadataExt;

use crate::sync_account::portable::private_data_root;

const DIRECTORY: &str = "sync-integration-v2";
const MAX_RECORD: u64 = 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::sync_account::setup) struct Cursor {
    pub(super) integrated: Option<Integrated>,
    pub(super) offered: Option<Offer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) integrated_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resolution: Option<LocalResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) receiving: Option<Receiving>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) plugin_projection: Option<PluginProjection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receiving {
    pub(super) target: Integrated,
    pub(super) base: OwnerStates,
}

impl Cursor {
    /// Upgrades only values for which the exact legacy export is known. A
    /// projected digest describes the portable owner, never the signed bytes.
    pub(super) fn project_plugins(&mut self, projection: PluginProjection) {
        let project = |state: &mut OwnerStates| {
            if state.plugins == projection.wire {
                state.plugins = projection.portable;
            }
        };
        if let Some(integrated) = &mut self.integrated {
            project(&mut integrated.domains);
        }
        if let Some(receiving) = &mut self.receiving {
            project(&mut receiving.target.domains);
            project(&mut receiving.base);
        }
        if let Some(resolution) = &mut self.resolution {
            project(&mut resolution.predecessor.domains);
            project(&mut resolution.before);
            project(&mut resolution.after);
            if let Some(base) = &mut resolution.partial_base {
                project(base);
            }
        }
    }

    fn matches_installed(&self, mut installed: Integrated) -> bool {
        if self.integrated == Some(installed) {
            return true;
        }
        if let Some(projection) = self.plugin_projection
            && installed.domains.plugins == projection.wire
        {
            installed.domains.plugins = projection.portable;
            return self.integrated == Some(installed);
        }
        false
    }

    pub(super) fn can_publish_resolution(&self, remote: Integrated, local: OwnerStates) -> bool {
        self.resolution.is_some_and(|resolution| {
            resolution.kind == ResolutionKind::Files
                && resolution.predecessor == remote
                && resolution.after == local
                && resolution.before != local
                && remote.domains != local
        })
    }

    pub(super) fn discard_unapplied_resolution(&mut self, local: OwnerStates) -> bool {
        if self
            .resolution
            .is_some_and(|resolution| resolution.before == local && resolution.after != local)
        {
            self.resolution = None;
            true
        } else {
            false
        }
    }

    pub(super) fn finish_receive(&mut self, intent: LocalResolution) {
        self.offered = None;
        self.resolution = None;
        if let Some(base) = intent.partial_base {
            self.receiving = Some(Receiving {
                target: intent.predecessor,
                base,
            });
        } else {
            self.integrate(intent.predecessor);
        }
    }

    pub(super) fn integrate(&mut self, snapshot: Integrated) {
        self.receiving = None;
        if self.integrated != Some(snapshot) {
            self.integrated = Some(snapshot);
            self.integrated_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|duration| u64::try_from(duration.as_millis()).ok());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Integrated {
    pub(crate) head: ExactHead,
    pub(crate) domains: OwnerStates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExactHead {
    epoch: u64,
    pub(crate) revision: Id,
    inventory: Digest,
}

impl ExactHead {
    pub(super) fn matches_pin(self, pin: situate_core::sync_pin::Pin) -> bool {
        self.epoch == pin.epoch.get() && pin.head_revision == Some(self.revision)
    }

    pub(super) fn same_epoch(self, other: Self) -> bool {
        self.epoch == other.epoch
    }

    pub(super) fn precedes(self, latest: Self, log: &situate_sync_protocol::VerifiedLog) -> bool {
        self.same_epoch(latest)
            && self.revision != latest.revision
            && log.contains_revision(&self.revision)
    }

    pub(in crate::sync_account) fn new(epoch: u64, head: &Head) -> Self {
        let mut hash = Sha256::new().chain_update(b"situate-exact-head-v1");
        for unit in std::iter::once(head.manifest()).chain(head.payload()) {
            hash.update(unit.id);
            hash.update((unit.byte_length() as u64).to_be_bytes());
            hash.update(unit.digest);
        }
        Self {
            epoch,
            revision: head.revision(),
            inventory: hash.finalize().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    pub(super) operation: Id,
    pub(super) captured: Integrated,
}

/// The exact unpublished local result. This is not a service receipt or a
/// baseline for claiming the predecessor's workspace state has been installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalResolution {
    pub(super) predecessor: Integrated,
    pub(super) before: OwnerStates,
    pub(super) after: OwnerStates,
    #[serde(default, skip_serializing_if = "ResolutionKind::is_files")]
    pub(super) kind: ResolutionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) partial_base: Option<OwnerStates>,
}

impl LocalResolution {
    pub(super) fn received_postimage_matches(self, local: OwnerStates) -> bool {
        let after = self.after;
        match self.kind {
            ResolutionKind::Files => false,
            ResolutionKind::FileFastForward => local.files == after.files,
            ResolutionKind::Settings => local.header == after.header,
            ResolutionKind::ConversationAddition => local.conversations == after.conversations,
            ResolutionKind::PluginAddition => local.plugins == after.plugins,
            ResolutionKind::DraftRecovery => local.drafts == after.drafts,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ResolutionKind {
    #[default]
    Files,
    ConversationAddition,
    Settings,
    PluginAddition,
    DraftRecovery,
    FileFastForward,
}

impl ResolutionKind {
    fn is_files(&self) -> bool {
        *self == Self::Files
    }
}

// This lock serializes exchanges for one local binding, not workspace access.
pub(in crate::sync_account::setup) struct Store {
    directory: Dir,
    name: String,
    scope: Digest,
    _lease: File,
}

impl Store {
    pub(in crate::sync_account::setup) fn acquire(
        data: &Path,
        scope: PinScope,
    ) -> io::Result<Self> {
        let root = Dir::open_ambient_dir(private_data_root(data)?, ambient_authority())?;
        Self::acquire_in(&root, scope)
    }

    pub(super) fn acquire_in(root: &Dir, scope: PinScope) -> io::Result<Self> {
        let mut builder = DirBuilder::new();
        private_dir_builder(&mut builder);
        match root.create_dir_with(DIRECTORY, &builder) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let directory = root.open_dir_nofollow(DIRECTORY)?;
        let metadata = directory.try_clone()?.into_std_file().metadata()?;
        if metadata.mode() & 0o777 != 0o700 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(invalid());
        }
        let name = scope.binding.to_string();
        let lease = checked_file(
            &directory,
            &format!("{name}.lock"),
            options().write(true).create(true),
        )?;
        lease.try_lock().map_err(io::Error::from)?;
        barrier(root)?;
        let scope = Sha256::new()
            .chain_update(b"situate-integration-scope-v1")
            .chain_update(scope.binding.as_bytes())
            .chain_update(scope.service)
            .chain_update(scope.account.as_bytes())
            .chain_update(scope.copy.as_bytes())
            .chain_update(scope.device.as_bytes())
            .finalize()
            .into();
        Ok(Self {
            directory,
            name,
            scope,
            _lease: lease,
        })
    }

    pub(in crate::sync_account::setup) fn record_installed(
        &self,
        pin: &situate_core::sync_pin::Pin,
        installed: Integrated,
    ) -> io::Result<()> {
        if installed.head.epoch != pin.epoch.get()
            || Some(installed.head.revision) != pin.head_revision
        {
            return Err(invalid());
        }
        let mut state = self.load()?;
        if state.matches_installed(installed) {
            return Ok(());
        }
        if state != Cursor::default() {
            return Err(invalid());
        }
        state.integrate(installed);
        self.save(state)
    }

    pub(in crate::sync_account::setup) fn load(&self) -> io::Result<Cursor> {
        let file = match checked_file(&self.directory, &self.name, &options()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Cursor::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        let (digest, body) = bytes.split_at_checked(32).ok_or_else(invalid)?;
        if digest != self.checksum(body) {
            return Err(invalid());
        }
        let cursor = serde_json::from_slice(body).map_err(|_| invalid())?;
        barrier(&self.directory)?;
        Ok(cursor)
    }

    pub(super) fn save(&self, cursor: Cursor) -> io::Result<()> {
        let stage = format!("{}.stage", self.name);
        match self.directory.remove_file(&stage) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let mut file = checked_file(
            &self.directory,
            &stage,
            options().write(true).create_new(true),
        )?;
        let body = serde_json::to_vec(&cursor)?;
        file.write_all(&self.checksum(&body))?;
        file.write_all(&body)?;
        let mut batch = SyncBatch::default();
        batch.sync_file(file)?;
        batch.finish()?;
        self.directory.rename(&stage, &self.directory, &self.name)?;
        barrier(&self.directory)
    }

    /// Only the exact receipt and verified log may turn an offered capture into
    /// the local baseline, including when a later remote head is already pinned.
    pub(super) fn confirm(&self, epoch: u64, exact: &SignedEntry) -> io::Result<()> {
        let mut cursor = self.load()?;
        let Transition::Publication { head, .. } = &exact.body().transition else {
            return Err(invalid());
        };
        let head = ExactHead::new(epoch, head);
        if let Some(offer) = cursor.offered.filter(|offer| {
            offer.operation == exact.body().operation && offer.captured.head == head
        }) {
            if let Some(resolution) = cursor.resolution {
                if resolution.after != offer.captured.domains {
                    return Err(invalid());
                }
                cursor.resolution = None;
            }
            cursor.integrate(offer.captured);
            self.save(cursor)
        } else if cursor.integrated.is_none() && cursor.offered.is_none() {
            // An exact journal from before this device had a cursor supplies no capture proof.
            Ok(())
        } else {
            Err(invalid())
        }
    }

    fn checksum(&self, body: &[u8]) -> Digest {
        Sha256::new()
            .chain_update(self.scope)
            .chain_update(body)
            .finalize()
            .into()
    }
}

fn options() -> OpenOptions {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.read(true).mode(0o600).follow(FollowSymlinks::No);
    nonblocking_file_options(&mut options);
    options
}

fn checked_file(directory: &Dir, name: &str, options: &OpenOptions) -> io::Result<File> {
    let file = directory.open_with(name, options)?;
    if !file.metadata()?.is_file() || !is_private_record(&file.metadata()?) {
        return Err(invalid());
    }
    let file = file.into_std();
    if file.metadata()?.uid() != unsafe { libc::geteuid() } {
        return Err(invalid());
    }
    Ok(file)
}

fn barrier(directory: &Dir) -> io::Result<()> {
    let mut batch = SyncBatch::default();
    batch.sync_directory(directory)?;
    batch.finish()
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

#[cfg(test)]
mod tests {
    use std::{fs, num::NonZeroU64};

    use ring::signature::Ed25519KeyPair;
    use situate_sync_protocol::{EntryBody, Scope, UnitRef, UuidV4};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn reads_integration_state_written_before_local_resolution_intents() {
        let raw = br#"{"integrated":null,"offered":null,"integrated_at":25}"#;
        let reopened: Cursor = serde_json::from_slice(raw).unwrap();
        assert_eq!(reopened.integrated_at, Some(25));
        assert_eq!(reopened.resolution, None);
        assert_eq!(serde_json::to_vec(&reopened).unwrap(), raw);
    }

    #[test]
    fn an_install_receipt_still_matches_the_same_head_after_plugin_projection() {
        let wire = [4; 32];
        let portable = [5; 32];
        let installed = Integrated {
            head: ExactHead {
                epoch: 1,
                revision: [2; 32],
                inventory: [3; 32],
            },
            domains: OwnerStates {
                plugins: wire,
                ..Default::default()
            },
        };
        let mut state = Cursor {
            integrated: Some(installed),
            integrated_at: Some(44),
            ..Default::default()
        };
        let projection = PluginProjection { wire, portable };
        state.project_plugins(projection);
        state.plugin_projection = Some(projection);
        assert!(state.matches_installed(installed));
        assert_eq!(state.integrated_at, Some(44));
        assert!(!state.matches_installed(Integrated {
            head: ExactHead {
                inventory: [6; 32],
                ..installed.head
            },
            ..installed
        }));
        assert!(!state.matches_installed(Integrated {
            domains: OwnerStates {
                files: [7; 32],
                ..installed.domains
            },
            ..installed
        }));
        assert!(!state.matches_installed(Integrated {
            domains: OwnerStates {
                plugins: [8; 32],
                ..installed.domains
            },
            ..installed
        }));
    }

    #[test]
    fn legacy_plugin_projection_can_complete_an_already_installed_file_step() {
        let wire = [4; 32];
        let portable = [5; 32];
        let integrated = Integrated {
            head: ExactHead {
                epoch: 1,
                revision: [2; 32],
                inventory: [3; 32],
            },
            domains: OwnerStates {
                files: [6; 32],
                plugins: wire,
                ..Default::default()
            },
        };
        let latest = Integrated {
            head: ExactHead {
                revision: [7; 32],
                inventory: [8; 32],
                ..integrated.head
            },
            domains: OwnerStates {
                files: [9; 32],
                plugins: portable,
                ..integrated.domains
            },
        };
        let mut state = Cursor {
            integrated: Some(integrated),
            integrated_at: Some(44),
            receiving: Some(Receiving {
                target: latest,
                base: OwnerStates {
                    files: latest.domains.files,
                    ..integrated.domains
                },
            }),
            ..Default::default()
        };
        state.project_plugins(PluginProjection { wire, portable });
        let progress = state.receiving.unwrap();
        assert_eq!(progress.target, latest);
        assert_eq!(
            progress.base.reconcile(latest.domains, latest.domains),
            Some(latest.domains)
        );
        assert_eq!(progress.base, latest.domains);
        assert_eq!(state.integrated.unwrap().head, integrated.head);
        assert_eq!(state.integrated_at, Some(44));
    }

    #[test]
    fn a_completed_owner_step_can_reopen_without_acknowledging_the_revision() {
        let data = tempfile::tempdir().unwrap();
        let scope = PinScope {
            binding: Uuid::new_v4(),
            service: [1; 32],
            account: Uuid::new_v4(),
            device: Uuid::new_v4(),
            copy: Uuid::new_v4(),
        };
        let head = |id| {
            ExactHead::new(
                1,
                &Head::new(
                    [id; 32],
                    UnitRef::new([2; 32], 256, [id; 32]).unwrap(),
                    vec![],
                )
                .unwrap(),
            )
        };
        let base = Integrated {
            head: head(3),
            domains: OwnerStates::default(),
        };
        let remote = Integrated {
            head: head(4),
            domains: OwnerStates {
                header: [5; 32],
                drafts: [6; 32],
                ..base.domains
            },
        };
        let local = OwnerStates {
            files: [7; 32],
            ..base.domains
        };
        let merged = OwnerStates {
            files: local.files,
            ..remote.domains
        };
        let mut cursor = Cursor {
            integrated: Some(base),
            integrated_at: Some(44),
            ..Cursor::default()
        };
        let receive = super::super::fingerprint::receive_steps;
        let header = receive(base.domains, local, remote, merged).next().unwrap();
        cursor.resolution = Some(header);
        assert!(!cursor.discard_unapplied_resolution(header.after));
        cursor.finish_receive(header);
        let store = Store::acquire(data.path(), scope).unwrap();
        store.save(cursor).unwrap();
        drop(store);
        let store = Store::acquire(data.path(), scope).unwrap();
        let mut reopened = store.load().unwrap();
        assert_eq!(reopened.integrated, Some(base));
        assert_eq!(reopened.integrated_at, Some(44));
        let applied = reopened.receiving.unwrap();
        assert_eq!(applied.target, remote);
        assert_eq!(
            applied.base,
            OwnerStates {
                header: [5; 32],
                ..base.domains
            }
        );
        let current = OwnerStates {
            header: [8; 32],
            ..header.after
        };
        let result = applied.base.reconcile(current, remote.domains).unwrap();
        assert_eq!(
            result,
            OwnerStates {
                drafts: [6; 32],
                ..current
            }
        );
        let draft = receive(applied.base, current, remote, result)
            .next()
            .unwrap();
        assert_eq!(draft.kind, ResolutionKind::DraftRecovery);
        assert_eq!(draft.partial_base, None);
        reopened.finish_receive(draft);
        assert!(reopened.receiving.is_none());
        assert_eq!(reopened.integrated, Some(remote));
        assert_ne!(reopened.integrated_at, Some(44));
    }

    #[test]
    fn a_partial_settings_header_stays_pending_and_protects_a_later_settings_edit() {
        let local = OwnerStates::default();
        let incoming = Integrated {
            head: ExactHead::new(
                1,
                &Head::new(
                    [1; 32],
                    UnitRef::new([2; 32], 256, [3; 32]).unwrap(),
                    vec![],
                )
                .unwrap(),
            ),
            domains: OwnerStates {
                header: [4; 32],
                ..local
            },
        };
        let base = Integrated {
            head: ExactHead {
                revision: [5; 32],
                ..incoming.head
            },
            domains: local,
        };
        let mut cursor = Cursor {
            integrated: Some(base),
            integrated_at: Some(44),
            ..Cursor::default()
        };
        let receive = super::super::fingerprint::receive_steps;
        let intended = receive(local, local, incoming, incoming.domains)
            .next()
            .unwrap();
        assert_eq!(intended.partial_base, None);
        let first = super::super::fingerprint::settings_step(intended, b"Intermediate header");
        assert_ne!(first.after.header, incoming.domains.header);
        cursor.finish_receive(first);
        let cursor: Cursor = serde_json::from_slice(&serde_json::to_vec(&cursor).unwrap()).unwrap();
        assert_eq!(cursor.integrated, Some(base));
        assert_eq!(cursor.integrated_at, Some(44));
        let progress = cursor.receiving.unwrap();
        assert_eq!(progress.target, incoming);
        assert_eq!(progress.base, first.after);
        assert_eq!(
            progress.base.reconcile(first.after, incoming.domains),
            Some(incoming.domains)
        );
        let changed = OwnerStates {
            header: [6; 32],
            ..first.after
        };
        assert_eq!(progress.base.reconcile(changed, incoming.domains), None);
    }

    #[test]
    fn a_received_owner_postimage_does_not_depend_on_an_unrelated_local_edit() {
        let before = OwnerStates::default();
        let after = OwnerStates {
            drafts: [9; 32],
            ..before
        };
        let intent = LocalResolution {
            predecessor: Integrated {
                head: ExactHead {
                    epoch: 1,
                    revision: [2; 32],
                    inventory: [3; 32],
                },
                domains: after,
            },
            before,
            after,
            kind: ResolutionKind::DraftRecovery,
            partial_base: None,
        };
        let retained = OwnerStates {
            header: [6; 32],
            ..after
        };
        assert!(intent.received_postimage_matches(retained));
        assert!(!intent.received_postimage_matches(OwnerStates {
            drafts: [7; 32],
            ..retained
        }));
        assert!(
            !LocalResolution {
                kind: ResolutionKind::Files,
                ..intent
            }
            .received_postimage_matches(retained)
        );
    }

    #[test]
    fn reopens_only_committed_cursor_and_promotes_only_the_offered_head() {
        let data = tempfile::tempdir().unwrap();
        let target = PinScope {
            binding: Uuid::new_v4(),
            service: [1; 32],
            account: Uuid::new_v4(),
            device: Uuid::new_v4(),
            copy: Uuid::new_v4(),
        };
        let scope = Scope {
            service: target.service,
            account: UuidV4::from_bytes(*target.account.as_bytes()).unwrap(),
            copy: UuidV4::from_bytes(*target.copy.as_bytes()).unwrap(),
        };
        let signing = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
        let head = |digest| {
            Head::new(
                [3; 32],
                UnitRef::new([4; 32], 256, [digest; 32]).unwrap(),
                vec![],
            )
            .unwrap()
        };
        let entry = |operation, digest| {
            EntryBody {
                actor: UuidV4::from_bytes(*target.device.as_bytes()).unwrap(),
                operation,
                transition: Transition::Publication {
                    counter: NonZeroU64::MIN,
                    previous: [5; 32],
                    head: head(digest),
                },
            }
            .sign(&scope, &signing)
            .unwrap()
        };
        let offer = Offer {
            operation: [6; 32],
            captured: Integrated {
                head: ExactHead::new(1, &head(7)),
                domains: OwnerStates {
                    files: [8; 32],
                    ..OwnerStates::default()
                },
            },
        };
        let predecessor = Integrated {
            head: ExactHead::new(1, &head(9)),
            domains: OwnerStates {
                files: [10; 32],
                ..OwnerStates::default()
            },
        };
        let resolution = LocalResolution {
            predecessor,
            before: OwnerStates {
                files: [11; 32],
                ..OwnerStates::default()
            },
            after: offer.captured.domains,
            kind: ResolutionKind::Files,
            partial_base: None,
        };
        let store = Store::acquire(data.path(), target).unwrap();
        store
            .save(Cursor {
                offered: Some(offer),
                resolution: Some(resolution),
                ..Cursor::default()
            })
            .unwrap();
        assert!(Store::acquire(data.path(), target).is_err());
        drop(store);
        let dir = data.path().join(DIRECTORY);
        let path = dir.join(target.binding.to_string());
        fs::copy(&path, dir.join(format!("{}.stage", target.binding))).unwrap();
        let store = Store::acquire(data.path(), target).unwrap();
        let pending = store.load().unwrap();
        assert!(pending.integrated.is_none() && pending.integrated_at.is_none());
        assert!(pending.can_publish_resolution(predecessor, offer.captured.domains));
        assert!(!pending.can_publish_resolution(predecessor, resolution.before));
        let mut unchanged = pending;
        assert!(!unchanged.discard_unapplied_resolution(resolution.after));
        assert!(unchanged.discard_unapplied_resolution(resolution.before));
        assert!(unchanged.resolution.is_none());
        assert!(!pending.can_publish_resolution(
            Integrated {
                head: ExactHead::new(1, &head(8)),
                ..predecessor
            },
            offer.captured.domains
        ));
        assert!(store.confirm(1, &entry([9; 32], 7)).is_err());
        assert!(store.confirm(1, &entry(offer.operation, 10)).is_err());
        assert!(store.confirm(2, &entry(offer.operation, 7)).is_err());
        assert!(store.load().unwrap().integrated.is_none());
        store.confirm(1, &entry(offer.operation, 7)).unwrap();
        let applied = store.load().unwrap();
        assert!(applied.integrated_at.is_some());
        assert!(applied.resolution.is_none());
        store.confirm(1, &entry(offer.operation, 7)).unwrap();
        drop(store);
        let store = Store::acquire(data.path(), target).unwrap();
        assert_eq!(store.load().unwrap(), applied);
        assert_eq!(applied.integrated, Some(offer.captured));
        drop(store);
        let foreign = PinScope {
            copy: Uuid::new_v4(),
            ..target
        };
        assert!(
            Store::acquire(data.path(), foreign)
                .unwrap()
                .load()
                .is_err()
        );
        let mut bytes = fs::read(&path).unwrap();
        bytes[33] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(Store::acquire(data.path(), target).unwrap().load().is_err());
    }
}
