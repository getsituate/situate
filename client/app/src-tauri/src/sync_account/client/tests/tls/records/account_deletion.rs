use situate_sync_protocol::{
    CopyCatalogPage, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus,
    LabelRequest, Labels, ReservationRequest, ReservationResponse,
};

use super::*;
use crate::sync_account::deletion_ipc::{Action as Delete, Origin, Reply as Deletion};

const WINDOW: &str = "main";
const ACCOUNT_TEXT: &str = "00112233-4455-4677-8899-aabbccddeeff";
const DELETION_ID: &str = "0101010101010101010101010101010101010101010101010101010101010101";
const NO_CONTENT: &[u8] = b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn records(request: &[u8], reply: &[u8]) -> String {
    format!("a records {} {}\n", hex(request), hex(&record_reply(reply)))
}

fn deletion(path: &str, body: Value, response: &[u8]) -> String {
    let response = if response.is_empty() {
        "-".into()
    } else {
        hex(response)
    };
    format!(
        "a account-deletion {path} {} {response}\n",
        hex(body.to_string().as_bytes())
    )
}

async fn exchange<T>(
    tls: &mut TlsFixture,
    scripts: &[&str],
    operation: impl Future<Output = T>,
) -> T {
    tls.input
        .write_all(scripts.concat().as_bytes())
        .await
        .unwrap();
    let (result, _) = tokio::join!(operation, async {
        for script in scripts {
            let expected = if script.starts_with("a records ") {
                "recordRequest"
            } else {
                "deletionRequest"
            };
            assert_eq!(tls.read().await, json!({ (expected): true }));
        }
    });
    result
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn account_deletion_sends_once_and_requires_the_original_204() {
    for (response, expected) in [
        (
            Some(NO_CONTENT),
            Ok(Deletion::Deleted {
                credential_cleanup_pending: false,
            }),
        ),
        (Some(&b""[..]), Err(Reason::DeletionUnconfirmed)),
        (
            Some(
                &b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            ),
            Err(Reason::DeletionUnconfirmed),
        ),
        (None, Err(Reason::SessionExpired)),
    ] {
        let pki = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let vault_dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
        let mut tls = TlsFixture::start(pki.path());
        let launch = tls.read().await;
        let client = fixture_client(&launch, "a", NAMESPACE);
        sign_in(&mut tls, "a", &client, data.path(), &vault).await;
        let perform = |window: &str, request| {
            client.deletion.perform(
                &client,
                data.path(),
                vault.clone(),
                Origin {
                    window: window.to_owned(),
                    generation: None,
                },
                &|| true,
                request,
            )
        };
        let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
        let owner = SessionIdentity {
            account: scope.account,
            device: UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap(),
        };
        let identity_request = ReservationRequest::Identify {
            service: scope.service,
        };
        let identify = records(
            &identity_request.encode(),
            &ReservationResponse::Identity(owner)
                .encode(identity_request)
                .unwrap(),
        );
        let catalog = CopyCatalogRequest::new(
            AccountScope {
                service: scope.service,
                account: owner.account,
            },
            None,
            128,
        )
        .unwrap();
        let catalog_reply = CopyCatalogPage {
            rows: vec![CopyCatalogRow {
                copy: scope.copy,
                state: CopyCatalogState::Active {
                    tip: [1; 32],
                    devices: vec![(owner.device, CopyDeviceStatus::Eligible)],
                },
            }],
        }
        .encode(catalog)
        .unwrap();
        let catalog = records(&catalog.encode(), &catalog_reply);
        let labels = LabelRequest::Read {
            scope: AccountScope {
                service: scope.service,
                account: owner.account,
            },
            copies: vec![scope.copy],
            devices: Vec::new(),
        };
        let names = Labels {
            copies: [(scope.copy, "Garden notes".into())].into(),
            ..Labels::default()
        };
        let labels = records(&labels.encode().unwrap(), &names.encode(&labels).unwrap());
        let Ok(Deletion::Review {
            flow,
            account,
            copies,
            names,
            ..
        }) = exchange(
            &mut tls,
            &[&identify, &catalog, &labels],
            perform(
                WINDOW,
                Delete::Review {
                    email: ADDRESS.into(),
                },
            ),
        )
        .await
        else {
            panic!("expected review")
        };
        assert_eq!(account.to_string(), ACCOUNT_TEXT);
        assert_eq!(copies, [uuid::Uuid::from_bytes(*scope.copy.as_bytes())]);
        assert_eq!(
            names.workspace_names.get(&copies[0]).map(String::as_str),
            Some("Garden notes")
        );
        assert_eq!(
            perform(WINDOW, Delete::Confirm { flow }).await,
            Err(Reason::InvalidInput)
        );
        assert_eq!(
            perform("workspace-other", Delete::SendCode { flow }).await,
            Err(Reason::Expired)
        );
        assert_eq!(
            client
                .deletion
                .perform(
                    &client,
                    data.path(),
                    vault.clone(),
                    Origin {
                        window: WINDOW.into(),
                        generation: None
                    },
                    &|| false,
                    Delete::SendCode { flow },
                )
                .await,
            Err(Reason::Unavailable)
        );
        let payload = json!({"challengeId": DELETION_ID}).to_string();
        let code_reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let code = deletion(
            "email-code",
            json!({"accountId": ACCOUNT_TEXT}),
            code_reply.as_bytes(),
        );
        assert_eq!(
            exchange(
                &mut tls,
                &[&identify, &code],
                perform(WINDOW, Delete::SendCode { flow })
            )
            .await,
            Ok(Deletion::CodeSent)
        );
        let verification = deletion(
            "verify-code",
            json!({"accountId": ACCOUNT_TEXT, "challengeId": DELETION_ID, "code": "012345"}),
            NO_CONTENT,
        );
        assert_eq!(
            exchange(
                &mut tls,
                &[&identify, &verification],
                perform(
                    WINDOW,
                    Delete::VerifyCode {
                        flow,
                        code: "012345".into()
                    }
                )
            )
            .await,
            Ok(Deletion::Verified)
        );
        let actual = if let Some(response) = response {
            let confirm = deletion(
                "confirm",
                json!({"accountId": ACCOUNT_TEXT, "challengeId": DELETION_ID}),
                response,
            );
            exchange(
                &mut tls,
                &[&identify, &confirm],
                perform(WINDOW, Delete::Confirm { flow }),
            )
            .await
        } else {
            let replacement = records(
                &identity_request.encode(),
                &ReservationResponse::Identity(SessionIdentity {
                    account: scope.copy,
                    ..owner
                })
                .encode(identity_request)
                .unwrap(),
            );
            exchange(
                &mut tls,
                &[&replacement],
                perform(WINDOW, Delete::Confirm { flow }),
            )
            .await
        };
        assert_eq!(actual, expected);
        let proof = crate::sync_account::deletion_ipc::proof::confirmed;
        let exact = AccountScope {
            service: client.http.service_namespace(),
            account: owner.account,
        };
        assert_eq!(
            proof(&*vault, data.path(), exact),
            response == Some(NO_CONTENT)
        );
        assert!(!proof(&*vault, pki.path(), exact));
        assert!(!proof(
            &*vault,
            data.path(),
            AccountScope {
                service: [13; 32],
                ..exact
            }
        ));
        assert!(!proof(
            &*vault,
            data.path(),
            AccountScope {
                account: scope.copy,
                ..exact
            }
        ));
        assert_eq!(
            perform(WINDOW, Delete::Confirm { flow }).await,
            Err(Reason::Expired)
        );
        assert_eq!(
            client
                .execute(
                    data.path(),
                    &*vault,
                    Action::Session {
                        email: ADDRESS.into()
                    }
                )
                .await,
            Ok(Reply::Session {
                has_saved_session: response != Some(NO_CONTENT)
            })
        );
        tls.stop().await;
    }
}
