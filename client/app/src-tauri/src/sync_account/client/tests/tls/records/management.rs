use situate_sync_protocol::{ManagementCode, ReservationRejection};

use super::*;
use crate::sync_account::management::{
    ConfirmedManagement, ManagementAttempt, ManagementError, ManagementIntent, ManagementResult,
    ManagementSelection, ManagementState, eligible_devices, manage_copy, request_deletion_code,
    verify_deletion_code,
};

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut output, byte| {
        write!(output, "{byte:02x}").unwrap();
        output
    })
}

async fn script<T>(
    tls: &mut TlsFixture,
    exchanges: &[(&str, &[u8])],
    operation: impl Future<Output = T>,
) -> T {
    let ((), result) = tokio::join!(
        async {
            for (request, response) in exchanges {
                let encoded = encode_hex(response);
                let reply = if encoded.is_empty() { "-" } else { &encoded };
                tls.input
                    .write_all(format!("a records {request} {reply}\n").as_bytes())
                    .await
                    .unwrap();
                assert_eq!(tls.read().await, json!({"recordRequest": true}));
            }
        },
        operation,
    );
    result
}

fn selection() -> ManagementSelection {
    let uuid = |hex: &str| UuidV4::from_bytes(unhex(hex).try_into().unwrap()).unwrap();
    ManagementSelection::new(
        Scope {
            service: unhex(NAMESPACE).try_into().unwrap(),
            account: uuid(ACCOUNT),
            copy: uuid(COPY),
        },
        uuid(DEVICE),
    )
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn management_catalog_lists_only_current_eligible_device_ids() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let selected = selection();
    let identity = format!("8401835820{NAMESPACE}f6f61834");
    let identify = format!("{identity}80");
    let identity_reply = canonical_reply(&format!("{identity}8250{ACCOUNT}50{DEVICE}"));
    let identify_ok = (identify.as_str(), identity_reply.as_slice());
    let prefix = format!("8401835820{NAMESPACE}50{ACCOUNT}f61828");
    let catalog = format!("{prefix}82f61880");
    let tip = "34".repeat(32);
    let page = canonical_reply(&format!(
        "{prefix}828450{ACCOUNT}5820{tip}818250{ACCOUNT}00f68450{COPY}5820{tip}828250{COPY}018250{DEVICE}00f6"
    ));
    assert_eq!(
        script(
            &mut tls,
            &[identify_ok, (&catalog, &page)],
            eligible_devices(records(), selected)
        )
        .await,
        Ok(vec![selected.actor])
    );
    let superseded = canonical_reply(&format!("{prefix}818450{COPY}f68050{ACCOUNT}"));
    assert_eq!(
        script(
            &mut tls,
            &[identify_ok, (&catalog, &superseded)],
            eligible_devices(records(), selected)
        )
        .await,
        Err(RecordError::Rejected(reqwest::StatusCode::NOT_FOUND))
    );

    #[cfg(target_os = "macos")]
    {
        let count = std::sync::atomic::AtomicUsize::new(0);
        let check = || count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        let guarded = records().with_dispatch_check(&check).unwrap();
        assert_eq!(
            script(
                &mut tls,
                &[identify_ok],
                eligible_devices(guarded, selected)
            )
            .await,
            Err(RecordError::AdmissionClosed)
        );
    }
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn management_deletion_verifies_then_confirms_and_resolves_only_the_original_packet() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let local_note = workspace.path().join("note.md");
    std::fs::write(&local_note, "local edit").unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let selected = selection();
    let identity = format!("8401835820{NAMESPACE}f6f61834");
    let identify = format!("{identity}80");
    let identity_reply = canonical_reply(&format!("{identity}8250{ACCOUNT}50{DEVICE}"));
    let identify_ok = (identify.as_str(), identity_reply.as_slice());
    let prefix = format!("8401835820{NAMESPACE}50{ACCOUNT}50{COPY}");
    let transaction = "56".repeat(32);
    let wrong_owner = canonical_reply(&format!("{identity}8250{ACCOUNT}50{COPY}"));
    assert!(matches!(
        script(
            &mut tls,
            &[(&identify, &wrong_owner)],
            request_deletion_code(records(), data.path(), selected)
        )
        .await,
        Err(ManagementError::Transport(RecordError::InvalidInput)),
    ));
    let challenge = script(
        &mut tls,
        &[
            identify_ok,
            (
                &format!("{prefix}183780"),
                &canonical_reply(&format!(
                    "{prefix}1837825820{transaction}1b0000000100000000"
                )),
            ),
        ],
        request_deletion_code(records(), data.path(), selected),
    )
    .await
    .unwrap();
    assert_eq!(challenge.deadline().transaction, [b'V'; 32]);
    let verify = format!("{prefix}1836825820{transaction}46303031323334");
    let approval = script(
        &mut tls,
        &[
            identify_ok,
            (&verify, &canonical_reply(&format!("{prefix}183680"))),
        ],
        verify_deletion_code(
            records(),
            data.path(),
            &challenge,
            ManagementCode::from_bytes(*b"001234").unwrap(),
        ),
    )
    .await
    .unwrap();
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok],
            manage_copy(records(), data.path(), selected, ManagementAttempt::Lookup)
        )
        .await,
        Ok(ManagementState::Idle)
    ));

    let confirmation = ConfirmedManagement::delete(selected, approval).unwrap();
    let operation = confirmation.operation();
    let op = encode_hex(&operation);
    let submit = format!("{prefix}1823825820{op}815820{transaction}");
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok, (&submit, &[])],
            manage_copy(
                records(),
                data.path(),
                selected,
                ManagementAttempt::Confirm(confirmation)
            )
        )
        .await,
        Err(ManagementError::Transport(RecordError::Indeterminate)),
    ));

    let reopened = fixture_client(&launch, "a", NAMESPACE);
    let records = || {
        reopened
            .records(data.path(), vault.clone(), ADDRESS)
            .unwrap()
    };
    let lookup = format!("{prefix}18338218235820{op}");
    let absent = canonical_reply(&format!("{prefix}18338102"));
    let state = script(
        &mut tls,
        &[identify_ok, (&lookup, &absent)],
        manage_copy(records(), data.path(), selected, ManagementAttempt::Lookup),
    )
    .await
    .unwrap();
    assert!(
        matches!(state, ManagementState::Pending(value) if value.operation == operation && value.intent == ManagementIntent::Delete)
    );
    let stale = ManagementAttempt::RetryOriginal { operation: [0; 32] };
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok],
            manage_copy(records(), data.path(), selected, stale)
        )
        .await,
        Err(ManagementError::InvalidIntent),
    ));
    let committed = canonical_reply(&format!("{prefix}18238200f6"));
    let ManagementState::Resolved(receipt) = script(
        &mut tls,
        &[identify_ok, (&submit, &committed)],
        manage_copy(
            records(),
            data.path(),
            selected,
            ManagementAttempt::RetryOriginal { operation },
        ),
    )
    .await
    .unwrap() else {
        panic!("expected a terminal receipt")
    };
    assert_eq!(receipt.operation().operation, operation);
    assert_eq!(receipt.result(), ManagementResult::Committed);

    let lookup_receipt = canonical_reply(&format!("{prefix}18338200f6"));
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok, (&lookup, &lookup_receipt)],
            manage_copy(records(), data.path(), selected, ManagementAttempt::Lookup)
        )
        .await,
        Ok(ManagementState::Resolved(_)),
    ));
    receipt.acknowledge(data.path()).await.unwrap();
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok],
            manage_copy(records(), data.path(), selected, ManagementAttempt::Lookup)
        )
        .await,
        Ok(ManagementState::Idle)
    ));
    assert_eq!(std::fs::read_to_string(local_note).unwrap(), "local edit");
    tls.stop().await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn chooser_deletion_reopens_only_for_its_account_and_never_resends() {
    use crate::sync_account::management::lookup_chooser_deletion;

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let selected = selection().for_chooser_deletion();
    let owner = SessionIdentity {
        account: selected.scope.account,
        device: selected.actor,
    };
    let identity = format!("8401835820{NAMESPACE}f6f61834");
    let identify = format!("{identity}80");
    let identified = canonical_reply(&format!("{identity}8250{ACCOUNT}50{DEVICE}"));
    let identify_ok = (identify.as_str(), identified.as_slice());
    let prefix = format!("8401835820{NAMESPACE}50{ACCOUNT}50{COPY}");
    let transaction = "56".repeat(32);
    let challenge = script(
        &mut tls,
        &[
            identify_ok,
            (
                &format!("{prefix}183780"),
                &canonical_reply(&format!(
                    "{prefix}1837825820{transaction}1b0000000100000000"
                )),
            ),
        ],
        request_deletion_code(records(), data.path(), selected),
    )
    .await
    .unwrap();
    let verified = script(
        &mut tls,
        &[
            identify_ok,
            (
                &format!("{prefix}1836825820{transaction}46303132333435"),
                &canonical_reply(&format!("{prefix}183680")),
            ),
        ],
        verify_deletion_code(
            records(),
            data.path(),
            &challenge,
            ManagementCode::from_bytes(*b"012345").unwrap(),
        ),
    )
    .await
    .unwrap();
    let confirmed = ConfirmedManagement::delete(selected, verified).unwrap();
    let operation = encode_hex(&confirmed.operation());
    assert!(matches!(
        script(
            &mut tls,
            &[
                identify_ok,
                (
                    &format!("{prefix}1823825820{operation}815820{transaction}"),
                    &[]
                )
            ],
            manage_copy(
                records(),
                data.path(),
                selected,
                ManagementAttempt::Confirm(confirmed)
            )
        )
        .await,
        Err(ManagementError::Transport(RecordError::Indeterminate))
    ));

    let reopened = fixture_client(&launch, "a", NAMESPACE);
    let records = || {
        reopened
            .records(data.path(), vault.clone(), ADDRESS)
            .unwrap()
    };
    let competing = ManagementSelection::new(
        Scope {
            copy: owner.device,
            ..selected.scope
        },
        owner.device,
    )
    .for_chooser_deletion();
    assert!(matches!(
        script(
            &mut tls,
            &[identify_ok],
            request_deletion_code(records(), data.path(), competing)
        )
        .await,
        Err(ManagementError::Pending)
    ));
    let inspect = |owner| {
        lookup_chooser_deletion(records(), data.path(), selected.scope.service, owner, None)
    };
    for (other, identified_other) in [
        (
            SessionIdentity {
                account: selected.scope.copy,
                ..owner
            },
            format!("{identity}8250{COPY}50{DEVICE}"),
        ),
        (
            SessionIdentity {
                device: selected.scope.copy,
                ..owner
            },
            format!("{identity}8250{ACCOUNT}50{COPY}"),
        ),
    ] {
        assert!(matches!(
            script(&mut tls, &[identify_ok], inspect(other)).await,
            Err(ManagementError::InvalidIntent)
        ));
        assert!(
            script(
                &mut tls,
                &[(&identify, &canonical_reply(&identified_other))],
                inspect(other)
            )
            .await
            .unwrap()
            .is_none()
        );
    }

    let lookup = format!("{prefix}18338218235820{operation}");
    let absent = canonical_reply(&format!("{prefix}18338102"));
    let denied = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    for reply in [absent.as_slice(), denied] {
        let pending = script(&mut tls, &[identify_ok, (&lookup, reply)], inspect(owner))
            .await
            .unwrap();
        assert!(
            matches!(pending, Some((copy, ManagementState::Pending(_))) if copy == selected.scope.copy)
        );
    }
    let committed = canonical_reply(&format!("{prefix}18338200f6"));
    let Some((copy, ManagementState::Resolved(receipt))) = script(
        &mut tls,
        &[identify_ok, (&lookup, &committed)],
        inspect(owner),
    )
    .await
    .unwrap() else {
        panic!("expected the exact deletion receipt")
    };
    assert_eq!(copy, selected.scope.copy);
    assert_eq!(receipt.result(), ManagementResult::Committed);
    receipt.acknowledge(data.path()).await.unwrap();
    assert!(
        script(&mut tls, &[identify_ok], inspect(owner))
            .await
            .unwrap()
            .is_none()
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn management_fence_checks_scope_and_does_not_read_another_action_receipt() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let selected = selection();
    let confirm = ConfirmedManagement::fence(selected, selected.actor).unwrap();
    let op = encode_hex(&confirm.operation());
    let identify = format!("8401835820{NAMESPACE}f6f61834");
    let identify_request = format!("{identify}80");
    let identity_reply = canonical_reply(&format!("{identify}8250{ACCOUNT}50{DEVICE}"));
    let identify_ok = (identify_request.as_str(), identity_reply.as_slice());
    let prefix = format!("8401835820{NAMESPACE}50{ACCOUNT}50{COPY}");
    let wrong_scope = format!("8401835820{NAMESPACE}50{ACCOUNT}50{DEVICE}");
    let fence = format!("{prefix}1821825820{op}8150{DEVICE}");
    assert!(matches!(
        script(
            &mut tls,
            &[
                identify_ok,
                (
                    &fence,
                    &canonical_reply(&format!("{wrong_scope}18218200f6"))
                )
            ],
            manage_copy(
                records(),
                data.path(),
                selected,
                ManagementAttempt::Confirm(confirm)
            ),
        )
        .await,
        Err(ManagementError::Transport(RecordError::Indeterminate))
    ));
    let lookup = format!("{prefix}18338218215820{op}");
    let receipt = script(
        &mut tls,
        &[
            identify_ok,
            (&lookup, &canonical_reply(&format!("{prefix}1833820104"))),
        ],
        manage_copy(records(), data.path(), selected, ManagementAttempt::Lookup),
    )
    .await
    .unwrap();
    let ManagementState::Resolved(receipt) = receipt else {
        panic!("expected a terminal receipt")
    };
    assert_eq!(
        receipt.operation().intent,
        ManagementIntent::Fence {
            device: selected.actor
        }
    );
    assert_eq!(
        receipt.result(),
        ManagementResult::Rejected(ReservationRejection::InvalidTransition)
    );
    tls.stop().await;
}
