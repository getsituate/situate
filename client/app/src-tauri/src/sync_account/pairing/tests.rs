use super::*;

pub(in crate::sync_account) async fn resume_with_vaults(
    client: &Arc<Client>,
    data: &Path,
    email: &str,
    target: PairingTarget,
    keys: &PairingKeys<'_>,
    resume: PairingResume,
    vaults: (Arc<dyn Vault>, Arc<dyn Vault>),
) -> Result<PairingAdmission, PairingError> {
    admission::resume(
        Selection {
            client: Arc::clone(client),
            data: data.to_owned(),
            email: email.to_owned(),
            target,
            account_vault: vaults.0,
            key_vault: vaults.1,
            #[cfg(any(target_os = "macos", windows))]
            dispatch: None,
        },
        resume,
        keys,
    )
    .await
}

#[cfg(any(target_os = "macos", windows))]
pub(in crate::sync_account) fn workspace_pairing_with_vault(
    client: Arc<Client>,
    data: &Path,
    email: &str,
    target: PairingTarget,
    account_vault: Arc<dyn Vault>,
    dispatch: Arc<dyn Fn() -> bool + Send + Sync>,
    lease: std::fs::File,
) -> WorkspacePairing {
    lease.try_lock_shared().unwrap();
    WorkspacePairing(Selection {
        client,
        data: data.to_owned(),
        email: email.to_owned(),
        target,
        key_vault: account_vault.clone(),
        account_vault,
        dispatch: Some(WorkspaceDispatch {
            allowed: dispatch,
            lease: Arc::new(lease),
        }),
    })
}

pub(in crate::sync_account) async fn resume_cancellation_with_vault(
    client: Arc<Client>,
    data: &Path,
    email: &str,
    target: PairingTarget,
    account_vault: Arc<dyn Vault>,
) -> Result<(), PairingError> {
    cancellation::resume(Selection {
        client,
        data: data.to_owned(),
        email: email.to_owned(),
        target,
        key_vault: account_vault.clone(),
        #[cfg(any(target_os = "macos", windows))]
        dispatch: None,
        account_vault,
    })
    .await
}

pub(in crate::sync_account) fn recipient_actor_after_opening(
    session: (Arc<Client>, Arc<dyn Vault>, &Path, &str),
    owner: actor::Owner,
    view: PairingView,
    keys: actor::DeviceKeys,
    salts: ([u8; 32], [u8; 32]),
) -> actor::AttemptActor {
    let (client, account_vault, data, email) = session;
    let target = PairingTarget {
        binding: owner.binding.binding,
        scope: view.scope,
        device: view.context.recipient.device,
        returning: false,
    };
    let role = PairingRole::Recipient;
    let mut transcript = PairingTranscript::new(view).unwrap();
    for (role, salt) in [(PairingRole::Approver, salts.0), (role, salts.1)] {
        transcript
            .record_commitment(
                &view,
                role,
                device(view.context, role),
                view.salt_commitment(role, &salt),
            )
            .unwrap();
    }
    transcript
        .record_opening(&view, role, target.device, salts.1)
        .unwrap();
    actor::AttemptActor::spawn(
        owner,
        PairingAttempt {
            selection: Selection {
                client,
                account_vault: account_vault.clone(),
                data: data.to_owned(),
                email: email.to_owned(),
                target,
                key_vault: account_vault,
                #[cfg(any(target_os = "macos", windows))]
                dispatch: None,
            },
            view,
            live: Some(Live {
                role,
                deadline: Deadline {
                    joined: Instant::now(),
                    expires: view.context.expires,
                },
                transcript,
                salt: None,
                confirmed: Confirmation::None,
                _claim: Claim::take(target).unwrap(),
            }),
        },
        keys,
    )
    .unwrap()
}

#[test]
fn a_clock_rollback_never_extends_the_local_comparison_window() {
    let joined = Instant::now();
    let deadline = Deadline {
        joined,
        expires: 10_000,
    };
    assert_eq!(
        deadline
            .remaining(joined, Duration::from_secs(9995))
            .unwrap(),
        Duration::from_secs(5)
    );
    assert!(matches!(
        deadline.remaining(joined, Duration::from_secs(10_000)),
        Err(PairingError::Expired)
    ));
    assert!(matches!(
        deadline.remaining(joined + Duration::from_secs(600), Duration::from_secs(9000)),
        Err(PairingError::Expired)
    ));
    assert!(matches!(
        deadline.remaining(joined - Duration::from_secs(1), Duration::from_secs(9999)),
        Err(PairingError::Expired)
    ));
}

#[test]
fn a_second_interaction_cannot_replace_the_selected_devices_comparison() {
    let target = PairingTarget {
        binding: uuid::Uuid::new_v4(),
        scope: Scope {
            service: [2; 32],
            account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
            copy: "fedcba98-7654-4210-b123-456789abcdef".parse().unwrap(),
        },
        device: "12345678-9abc-4def-8012-3456789abcde".parse().unwrap(),
        returning: false,
    };
    let claim = Claim::take(target).unwrap();
    assert!(matches!(
        Claim::take(PairingTarget {
            binding: uuid::Uuid::new_v4(),
            ..target
        }),
        Err(PairingError::Busy)
    ));
    let signer = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let mut keys = PairingKeys {
        scope: target.pin_scope(),
        signing: &signer,
        hpke: &[9; 32],
    };
    assert_eq!(target.local_device(&keys).unwrap().device, target.device);
    keys.scope.copy = uuid::Uuid::new_v4();
    assert!(matches!(
        target.local_device(&keys),
        Err(PairingError::ScopeMismatch)
    ));
    drop(claim);
    Claim::take(target).unwrap();
}

#[tokio::test]
async fn neither_role_confirms_without_both_openings() {
    use crate::sync_account::{Reason, local_http::LocalHttp};
    struct UnavailableVault;
    impl Vault for UnavailableVault {
        fn read(&self, _: &str) -> Result<Option<[u8; 32]>, Reason> {
            Err(Reason::Storage)
        }
        fn write(&self, _: &str, _: &[u8; 32]) -> Result<(), Reason> {
            panic!("no key write")
        }
        fn remove(&self, _: &str) -> Result<(), Reason> {
            panic!("no key deletion")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(Client::new(LocalHttp::test_plaintext(0), b"pairing-tests"));
    let scope = Scope {
        service: [14; 32],
        account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        copy: "fedcba98-7654-4210-b123-456789abcdef".parse().unwrap(),
    };
    let a = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let b = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let approver = LocalRecoveryRecipient::from_local_keys(
        "12345678-9abc-4def-8012-3456789abcde".parse().unwrap(),
        &a,
        &[3; 32],
    )
    .unwrap()
    .record();
    let recipient = LocalRecoveryRecipient::from_local_keys(
        "00112233-4455-4677-8899-aabbccddee77".parse().unwrap(),
        &b,
        &[4; 32],
    )
    .unwrap()
    .record();
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600;
    let context = PairingContext {
        attempt: [5; 32],
        pin: [6; 32],
        expires,
        epoch: 1.try_into().unwrap(),
        recovery_generation: 1.try_into().unwrap(),
        approver,
        recipient,
    };
    let view = PairingView { scope, context };
    for (role, device, signing, hpke) in [
        (PairingRole::Approver, approver, &a, &[3; 32]),
        (PairingRole::Recipient, recipient, &b, &[4; 32]),
    ] {
        let target = PairingTarget {
            binding: uuid::Uuid::new_v4(),
            scope,
            device: device.device,
            returning: true,
        };
        let keys = PairingKeys {
            scope: target.pin_scope(),
            signing,
            hpke,
        };
        let mut transcript = PairingTranscript::new(view).unwrap();
        let commitment = view.salt_commitment(role, &[7; 32]);
        transcript
            .record_commitment(&view, role, device.device, commitment)
            .unwrap();
        let selection = Selection {
            client: Arc::clone(&client),
            account_vault: Arc::new(UnavailableVault),
            data: dir.path().to_owned(),
            email: "pairing@example.test".to_owned(),
            target,
            key_vault: Arc::new(UnavailableVault),
            #[cfg(any(target_os = "macos", windows))]
            dispatch: None,
        };
        let mut attempt = PairingAttempt {
            selection,
            view,
            live: Some(Live {
                role,
                deadline: Deadline {
                    joined: Instant::now(),
                    expires,
                },
                transcript,
                salt: Some(Zeroizing::new([7; 32])),
                confirmed: Confirmation::None,
                _claim: Claim::take(target).unwrap(),
            }),
        };
        assert!(matches!(
            attempt
                .confirm_comparison(ComparisonDecision::Matches, &keys)
                .await,
            Err(PairingError::NotCompared)
        ));
        assert!(matches!(
            attempt.poll_comparison().await,
            Err(PairingError::Closed)
        ));
        assert!(matches!(
            attempt.poll_approve(&keys).await,
            Err(PairingError::Closed)
        ));
        assert!(matches!(
            attempt.poll_admit(&keys).await,
            Err(PairingError::Closed)
        ));
    }
}
