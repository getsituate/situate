use std::fs;

use situate_core::{content::ContentStore, sync_pin::KeyRef};
use situate_sync_protocol::{GenesisAttachment, LocalRecoveryRecipient, create_recovery};
use uuid::Uuid;

use super::*;
use crate::sync_account::upload::{
    ConversationExport, SealContext, WorkspaceRecords, seal_revision,
};

#[test]
fn first_restart_head_and_ciphertext_reopen_without_an_exchange_publication() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path();
    let source = Pin {
        scope: PinScope {
            binding: Uuid::new_v4(),
            service: [1; 32],
            account: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            device: Uuid::new_v4(),
        },
        genesis_key: [2; 32],
        counter: 1,
        entry_hash: [3; 32],
        epoch: NonZeroU64::MIN,
        recovery_generation: NonZeroU64::MIN,
        head_revision: Some([4; 32]),
        key_ref: KeyRef::new(Uuid::new_v4()),
    };
    let staged = PinScope {
        binding: Uuid::new_v4(),
        copy: Uuid::new_v4(),
        ..source.scope
    };
    let (scope, actor) = scope_for(staged).unwrap();
    let (old, _) = scope_for(source.scope).unwrap();
    let key = [5; 32];
    let cutover = [6; 32];
    let signing = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let creator = LocalRecoveryRecipient::from_local_keys(actor, &signing, &[8; 32])
        .unwrap()
        .record();
    let (_, recovery) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &key,
        &creator.signing_key,
    )
    .unwrap();
    let genesis = EntryBody {
        actor,
        operation: [9; 32],
        transition: Transition::Genesis {
            creator,
            record_hash: recovery.record.hash(&scope),
            restart: Some(RestartBinding {
                old_copy: old.copy,
                old_tip: source.entry_hash,
                cutover_operation: cutover,
            }),
        },
    }
    .sign(&scope, &signing)
    .unwrap();
    let submission = GenesisSubmission::new(
        scope,
        genesis.clone(),
        GenesisAttachment {
            record: recovery.record,
            ciphertext: &recovery.ciphertext,
        },
    )
    .unwrap();
    let pin = Pin {
        scope: staged,
        genesis_key: creator.signing_key,
        counter: 0,
        entry_hash: genesis.hash(&scope),
        head_revision: None,
        ..source
    };
    let stage = RestartStage::open(data, source, staged, cutover).unwrap();
    stage.record_genesis(submission).unwrap();
    assert!(matches!(stage.reopen(), Err(RestartError::NoPending)));
    let workspace = data.join("workspace");
    fs::create_dir_all(workspace.join(".situate")).unwrap();
    fs::write(workspace.join("Note.md"), "Staged before editing").unwrap();
    let store = ContentStore::open(&workspace).unwrap();
    let git = store
        .capture_git_history(&workspace, data, 1024 * 1024)
        .unwrap();
    let prepared = seal_revision(
        SealContext {
            scope,
            epoch: NonZeroU64::MIN,
            content_key: &key,
            revision: [10; 32],
            parent: None,
        },
        git,
        WorkspaceRecords {
            header: b"header".to_vec(),
            conversations: ConversationExport::empty_fixture(),
            plugins: b"plugins".to_vec(),
            file_drafts: b"drafts".to_vec(),
        },
        data,
        1024 * 1024,
    )
    .unwrap();
    let offered = prepared.head.clone();
    stage
        .record_capture(pin, [11; 32], prepared, &signing)
        .unwrap();
    drop(stage);
    fs::write(workspace.join("Note.md"), "A later local edit").unwrap();
    let stage = RestartStage::open(data, source, staged, cutover).unwrap();
    let (reopened, pending, log) = stage.load().unwrap();
    assert_eq!(reopened.target().cutover, cutover);
    assert_eq!(reopened.target().old_scope, old);
    let (_, successor) = reopened.rebind_preview();
    assert_eq!(successor.first.body().operation, [11; 32]);
    assert!(
        matches!(&successor.first.body().transition, Transition::Publication { head, .. } if head == &offered)
    );
    let mut spool = stage.journal.open_publication_spool(&pending).unwrap();
    validate_spool(&mut spool, &offered, log.record().epoch).unwrap();
    assert!(
        MutationJournal::open(data, staged.binding)
            .unwrap()
            .pending()
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        RestartStage::open(data, source, staged, [12; 32])
            .unwrap()
            .reopen(),
        Err(RestartError::NoPending)
    ));
}
