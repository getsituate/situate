use std::{future::Future, path::PathBuf};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

use super::*;

mod sessions;
mod tls;
#[cfg(any(target_os = "macos", windows))]
mod workspace_smoke;

impl Client {
    async fn execute(
        &self,
        data: &Path,
        vault: &impl Vault,
        action: Action,
    ) -> Result<Reply, Failure> {
        let prepared = self.prepare(action).await;
        self.perform(data, vault, prepared).await
    }
}

const ATTEMPT_ID: uuid::Uuid = uuid::uuid!("efa92861-02fe-488a-a204-0861f8fe298e");
const CHALLENGE: &str = "0123456789abcdef0123456789abcdef";
const FRESH_CHALLENGE: &str = "fedcba9876543210fedcba9876543210";
const TICKET: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";
const BEARER: &str = "b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1";
const ADDRESS: &str = "  Person+sync@EXAMPLE.TEST  ";
const OTHER_ADDRESS: &str = "person+sync@example.test";

#[tokio::test(start_paused = true)]
async fn record_admission_uses_the_current_session_after_a_busy_lease() {
    for signing_out in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let vault_dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
        vault.write("fixture-bearer", &[42; 32]).unwrap();
        let session = RecordSession {
            lock_path: data.path().join("sync-account-local-v1/account.lock"),
            markers: SessionMarkers::new(data.path(), "fixture"),
            bearer_key: "fixture-bearer".into(),
            vault,
            worker: Arc::new(Semaphore::new(1)),
        };
        let lease = lock_account(&session.lock_path).unwrap();
        let mut admission = Box::pin(session.admit());
        tokio::select! {
            biased;
            _ = &mut admission => panic!("Admission finished while the account was occupied"),
            _ = tokio::task::yield_now() => (),
        }
        if signing_out {
            session.markers.begin_sign_out().unwrap();
        }
        drop(lease);
        let result = admission.await;
        if signing_out {
            assert!(matches!(result, Err(RecordError::SessionExpired)));
        } else {
            let (held, bearer, _worker) = result.unwrap();
            assert_eq!(bearer, "2a".repeat(32));
            assert!(matches!(
                lock_account(&session.lock_path),
                Err(Reason::Busy)
            ));
            drop(held);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_lease_that_stays_occupied_reports_busy_within_the_admission_budget() {
    let data = tempfile::tempdir().unwrap();
    let session = RecordSession {
        lock_path: data.path().join("account.lock"),
        markers: SessionMarkers::new(data.path(), "fixture"),
        bearer_key: "fixture-bearer".into(),
        vault: Arc::new(TestVault(data.path().to_owned())),
        worker: Arc::new(Semaphore::new(1)),
    };
    let _lease = lock_account(&session.lock_path).unwrap();
    let started = tokio::time::Instant::now();
    assert!(matches!(session.admit().await, Err(RecordError::Busy)));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn looking_for_saved_sign_ins_does_not_create_account_storage() {
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = TestVault(vault_dir.path().to_owned());
    let (client, listener) = setup(b"profile").await;

    assert_eq!(client.saved_accounts(data.path(), &vault, None), Ok(vec![]));
    assert!(fs::read_dir(data.path()).unwrap().next().is_none());

    request_challenge(&client, &listener, data.path(), &vault, ADDRESS, CHALLENGE).await;
    let lock = client.lock_path(data.path());
    let (reopened, _) = setup(b"profile").await;
    assert_eq!(
        reopened.saved_accounts(data.path(), &vault, None),
        Ok(vec![])
    );
    let files: Vec<_> = fs::read_dir(lock.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files, [lock]);
    assert!(fs::read_dir(vault_dir.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn existing_sign_ins_become_discoverable_without_issuing_a_new_code() {
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = TestVault(vault_dir.path().to_owned());
    let (client, _) = setup(b"profile-a").await;
    let first = "garden@example.test";
    let second = "library@example.test";
    let lookup = |email: &str| Action::Session {
        email: email.into(),
    };
    for email in [first, second] {
        let scope = client.account_scope(email);
        vault.write(&format!("{scope}:bearer"), &[6; 32]).unwrap();
    }
    let saved = Ok(Reply::Session {
        has_saved_session: true,
    });
    assert_eq!(
        client.execute(data.path(), &vault, lookup(first)).await,
        saved
    );

    let (reopened, _) = setup(b"profile-a").await;
    let exchange_lease = client.lock(data.path()).unwrap();
    assert!(matches!(reopened.lock(data.path()), Err(Reason::Busy)));
    assert_eq!(
        reopened.execute(data.path(), &vault, lookup(second)).await,
        saved
    );
    assert_eq!(
        reopened.saved_accounts(data.path(), &vault, None).unwrap(),
        vec![first, second]
    );
    assert_eq!(
        reopened
            .saved_accounts(data.path(), &vault, Some(client.account_locator(second)))
            .unwrap(),
        vec![second]
    );
    drop(exchange_lease);
    assert!(
        reopened
            .saved_accounts(data.path(), &vault, Some([17; 32]))
            .unwrap()
            .is_empty()
    );
    let (other_profile, _) = setup(b"profile-b").await;
    assert!(
        other_profile
            .saved_accounts(data.path(), &vault, None)
            .unwrap()
            .is_empty()
    );

    SessionMarkers::new(data.path(), &client.account_scope(second))
        .begin_sign_out()
        .unwrap();
    assert_eq!(
        reopened.saved_accounts(data.path(), &vault, None).unwrap(),
        vec![first]
    );
}

#[test]
fn sync_test_profiles_use_distinct_credentials_without_moving_existing_ones() {
    let worktree = b"/worktrees/situate/client/app/src-tauri";
    let ordinary = format!("{:x}", Sha256::digest(worktree));
    let primary = worktree_scope(worktree, Some("primary"));
    let secondary = worktree_scope(worktree, Some("secondary"));
    assert_eq!(worktree_scope(worktree, None), ordinary);
    assert_ne!(primary, secondary);
    assert_ne!(primary, ordinary);
    assert_ne!(secondary, ordinary);
    assert_ne!(
        primary,
        worktree_scope(b"another checkout", Some("primary"))
    );
}

struct TestVault(PathBuf);

impl Vault for TestVault {
    fn read(&self, key: &str) -> Result<Option<Secret>, Reason> {
        match fs::read(self.0.join(key.replace(':', "-"))) {
            Ok(bytes) => Ok(Some(bytes.try_into().map_err(|_| Reason::Storage)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Reason::Storage),
        }
    }

    fn write(&self, key: &str, secret: &Secret) -> Result<(), Reason> {
        fs::write(self.0.join(key.replace(':', "-")), secret).map_err(|_| Reason::Storage)
    }

    fn remove(&self, key: &str) -> Result<(), Reason> {
        fs::remove_file(self.0.join(key.replace(':', "-"))).map_err(|_| Reason::Storage)
    }
}

struct Call {
    stream: TcpStream,
    body: Value,
    authorization: Option<String>,
}

impl Call {
    async fn receive(listener: &TcpListener, path: &str) -> Self {
        use tokio::time::{Duration, timeout};
        timeout(Duration::from_secs(3), async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), format!("POST /v1/account/{path} HTTP/1.1"));
            let mut len = 0;
            let mut authorization = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.trim_end().split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    len = value.trim().parse::<usize>().unwrap();
                } else if name.eq_ignore_ascii_case("authorization") {
                    authorization = Some(value.trim().to_owned());
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await.unwrap();
            Self {
                stream: reader.into_inner(),
                body: if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                },
                authorization,
            }
        })
        .await
        .expect("account request")
    }

    async fn json(self, body: Value) {
        let body = body.to_string();
        self.send(&format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())).await;
    }

    async fn send(mut self, raw: &str) {
        self.stream.write_all(raw.as_bytes()).await.unwrap();
    }

    fn continuity(&self) -> String {
        let key = self.body["deviceCredential"]
            .as_str()
            .expect("continuity credential");
        assert_eq!(key.len(), 64);
        assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
        key.to_owned()
    }
}

async fn setup(worktree: &[u8]) -> (Client, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = LocalHttp::test_plaintext(listener.local_addr().unwrap().port());
    (Client::new(http, worktree), listener)
}

fn request_code(email: &str) -> Action {
    Action::RequestCode {
        email: email.into(),
        attempt_id: ATTEMPT_ID,
    }
}

fn verify(email: &str, challenge: &str) -> Action {
    Action::VerifyCode {
        email: email.into(),
        challenge_id: challenge.into(),
        code: "123456".into(),
    }
}

fn confirm(email: &str) -> Action {
    Action::ConfirmCreation {
        email: email.into(),
        challenge_id: CHALLENGE.into(),
    }
}

async fn exchange<T>(
    operation: impl Future<Output = Result<Reply, Failure>>,
    responder: impl Future<Output = T>,
) -> (Result<Reply, Failure>, T) {
    tokio::join!(operation, responder)
}

async fn request_challenge(
    client: &Client,
    listener: &TcpListener,
    data: &Path,
    vault: &impl Vault,
    email: &str,
    challenge: &str,
) {
    let (result, _) = exchange(client.execute(data, vault, request_code(email)), async {
        Call::receive(listener, "email-code")
            .await
            .json(json!({"challengeId": challenge}))
            .await;
    })
    .await;
    assert_eq!(
        result,
        Ok(Reply::CodeSent {
            challenge_id: challenge.into()
        })
    );
}

#[tokio::test]
async fn lost_creation_reply_reopens_with_same_continuity_at_new_port() {
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = TestVault(credentials.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let (response, _) = exchange(
        client.execute(data.path(), &vault, request_code(ADDRESS)),
        async {
            let call = Call::receive(&listener, "email-code").await;
            assert_eq!(call.body, json!({"email": "Person+sync@example.test"}));
            assert!(call.authorization.is_none());
            call.json(json!({"challengeId": CHALLENGE})).await;
        },
    )
    .await;
    assert_eq!(
        response,
        Ok(Reply::CodeSent {
            challenge_id: CHALLENGE.into()
        })
    );

    let (result, continuity) = exchange(
        client.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            let call = Call::receive(&listener, "verify-code").await;
            assert_eq!(call.body["email"], "Person+sync@example.test");
            assert_eq!(call.body["code"], "123456");
            assert_eq!(call.body["challengeId"], CHALLENGE);
            let continuity = call.continuity();
            let mut entries = fs::read_dir(credentials.path()).unwrap();
            let saved = fs::read(entries.next().unwrap().unwrap().path()).unwrap();
            assert!(entries.next().is_none());
            assert!(saved == decode_secret(&continuity).unwrap());
            call.json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
            continuity
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::CreationRequired));
    assert_eq!(
        serde_json::to_value(result.unwrap()).unwrap(),
        json!({"kind": "creationRequired"})
    );
    assert_eq!(
        client
            .execute(data.path(), &vault, confirm(OTHER_ADDRESS))
            .await,
        Err(Reason::Rejected.into())
    );
    let (result, _) = exchange(
        client.execute(data.path(), &vault, confirm(ADDRESS)),
        async {
            let call = Call::receive(&listener, "confirm-creation").await;
            assert!(call.body["ticket"].as_str() == Some(TICKET));
            assert!(call.continuity() == continuity);
            // The server received the explicit confirmation but the reply did not make it back.
        },
    )
    .await;
    assert_eq!(result, Err(Reason::RequestFailed.into()));
    assert_eq!(
        client.execute(data.path(), &vault, confirm(ADDRESS)).await,
        Err(Reason::Rejected.into())
    );
    drop(client);

    let (reopened, restarted) = setup(b"worktree-a").await;
    assert_ne!(
        listener.local_addr().unwrap(),
        restarted.local_addr().unwrap()
    );
    let vault = TestVault(credentials.path().to_owned());
    let (result, _) = exchange(
        reopened.execute(data.path(), &vault, request_code(ADDRESS)),
        async {
            Call::receive(&restarted, "email-code")
                .await
                .json(json!({"challengeId": FRESH_CHALLENGE}))
                .await;
        },
    )
    .await;
    assert_eq!(
        result,
        Ok(Reply::CodeSent {
            challenge_id: FRESH_CHALLENGE.into()
        })
    );
    let (result, _) = exchange(
        reopened.execute(
            data.path(),
            &vault,
            verify("Person+sync@example.test", FRESH_CHALLENGE),
        ),
        async {
            let call = Call::receive(&restarted, "verify-code").await;
            assert!(call.continuity() == continuity);
            assert_eq!(call.body["challengeId"], FRESH_CHALLENGE);
            call.json(json!({"kind": "signedIn", "bearer": BEARER}))
                .await;
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::SignedIn));
    assert_eq!(
        serde_json::to_value(result.unwrap()).unwrap(),
        json!({"kind": "signedIn"})
    );
    drop(reopened);

    let signed_in = Client::new(
        LocalHttp::test_plaintext(restarted.local_addr().unwrap().port()),
        b"worktree-a",
    );
    assert_eq!(
        signed_in.saved_accounts(data.path(), &vault, None).unwrap(),
        vec!["Person+sync@example.test"]
    );
    assert_eq!(
        signed_in
            .execute(
                data.path(),
                &vault,
                Action::Session {
                    email: ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: true
        })
    );
    assert_eq!(
        signed_in
            .execute(
                data.path(),
                &vault,
                Action::Session {
                    email: OTHER_ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    assert_eq!(
        signed_in
            .execute(
                data.path(),
                &vault,
                Action::SignOutAll {
                    email: OTHER_ADDRESS.into()
                }
            )
            .await,
        Err(Reason::SessionExpired.into())
    );
    let (result, _) = exchange(
        signed_in.execute(
            data.path(),
            &vault,
            Action::SignOutAll {
                email: ADDRESS.into(),
            },
        ),
        async {
            let call = Call::receive(&restarted, "sign-out-all").await;
            assert!(call.authorization.as_deref() == Some(format!("Bearer {BEARER}").as_str()));
            assert!(call.body.is_null());
            call.send("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await;
        },
    )
    .await;
    assert_eq!(
        result,
        Ok(Reply::SignedOutAll {
            credential_cleanup_pending: false
        })
    );
    assert_eq!(
        serde_json::to_value(result.unwrap()).unwrap(),
        json!({"kind": "signedOutAll"})
    );
    assert_eq!(
        signed_in
            .execute(
                data.path(),
                &vault,
                Action::Session {
                    email: ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    assert_eq!(fs::read_dir(credentials.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn explicit_creation_saves_the_bearer_and_unauthorized_sign_out_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    assert_eq!(
        client.execute(dir.path(), &vault, confirm(ADDRESS)).await,
        Err(Reason::Rejected.into())
    );
    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    let (result, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::CreationRequired));
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::ConfirmCreation {
                    email: ADDRESS.into(),
                    challenge_id: FRESH_CHALLENGE.into(),
                }
            )
            .await,
        Err(Reason::Rejected.into())
    );
    let (result, _) = exchange(
        client.execute(dir.path(), &vault, confirm(ADDRESS)),
        async {
            Call::receive(&listener, "confirm-creation")
                .await
                .json(json!({"bearer": BEARER}))
                .await;
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::SignedIn));

    let (result, _) = exchange(
        client.execute(
            dir.path(),
            &vault,
            Action::SignOutAll {
                email: ADDRESS.into(),
            },
        ),
        async {
            let call = Call::receive(&listener, "sign-out-all").await;
            assert!(call.authorization.as_deref() == Some(format!("Bearer {BEARER}").as_str()));
            call.send(
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        },
    )
    .await;
    assert_eq!(result, Err(Reason::SessionExpired.into()));
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::Session {
                    email: ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
}

#[tokio::test]
async fn lost_verify_reply_reuses_only_that_worktrees_case_sensitive_account_credential() {
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = TestVault(credentials.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    request_challenge(&client, &listener, data.path(), &vault, ADDRESS, CHALLENGE).await;
    let (result, original) = exchange(
        client.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async { Call::receive(&listener, "verify-code").await.continuity() },
    )
    .await;
    assert_eq!(result, Err(Reason::RequestFailed.into()));
    drop(client);

    for (worktree, email, same) in [
        (b"worktree-a", "Person+sync@example.test", true),
        (b"worktree-a", OTHER_ADDRESS, false),
        (b"worktree-b", ADDRESS, false),
    ] {
        let (reopened, listener) = setup(worktree).await;
        request_challenge(
            &reopened,
            &listener,
            data.path(),
            &vault,
            email,
            FRESH_CHALLENGE,
        )
        .await;
        let (result, credential) = exchange(
            reopened.execute(data.path(), &vault, verify(email, FRESH_CHALLENGE)),
            async {
                let call = Call::receive(&listener, "verify-code").await;
                let credential = call.continuity();
                call.send(
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
                credential
            },
        )
        .await;
        assert_eq!(result, Err(Reason::Rejected.into()));
        assert_eq!(credential == original, same);
    }
}

#[tokio::test]
async fn requests_a_code_for_the_entered_email_without_substituting_a_domain() {
    let data = tempfile::tempdir().unwrap();
    let vault = TestVault(data.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let (result, _) = exchange(
        client.execute(
            data.path(),
            &vault,
            request_code(" \"Person..sync\"@SIGNUP.EXAMPLE.TEST "),
        ),
        async {
            let call = Call::receive(&listener, "email-code").await;
            assert_eq!(
                call.body,
                json!({"email": "\"Person..sync\"@signup.example.test"})
            );
            call.json(json!({"challengeId": CHALLENGE})).await;
        },
    )
    .await;
    assert_eq!(
        result,
        Ok(Reply::CodeSent {
            challenge_id: CHALLENGE.into()
        })
    );
}

#[test]
fn bounds_email_input_without_checking_its_grammar() {
    assert_eq!(canonical_email(" address ").unwrap(), "address");
    for invalid in ["", "Person\r\nBcc: other@example.test", &"x".repeat(1025)] {
        assert_eq!(canonical_email(invalid), Err(Reason::InvalidInput));
    }
}

#[tokio::test]
async fn refuses_redirect_and_caps_responses_even_with_no_declared_length() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let wrong = TcpListener::bind("127.0.0.1:0").await.unwrap();
    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    let (result, _) = exchange(client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)), async {
        Call::receive(&listener, "verify-code").await.send(&format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", wrong.local_addr().unwrap()
        )).await;
    }).await;
    assert_eq!(result, Err(Reason::InvalidResponse.into()));
    assert!(futures_util::FutureExt::now_or_never(wrong.accept()).is_none());
    let bytes = format!("{}{}", json!({"challengeId": CHALLENGE}), " ".repeat(4097));
    let (result, _) = exchange(
        client.execute(dir.path(), &vault, request_code(ADDRESS)),
        async {
            Call::receive(&listener, "email-code")
                .await
                .send(&format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{bytes}"
                ))
                .await;
        },
    )
    .await;
    assert_eq!(result, Err(Reason::InvalidResponse.into()));
}

#[tokio::test]
async fn sign_in_throttling_only_exposes_a_single_bounded_retry_delay() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    for (header, expected) in [
        ("1", Some(1)),
        ("3600", Some(3600)),
        ("0", None),
        ("3601", None),
        ("+4", None),
        ("5\r\nRetry-After: 6", None),
        ("invalid", None),
    ] {
        let (result, _) = exchange(
            client.execute(dir.path(), &vault, request_code(ADDRESS)),
            async {
                Call::receive(&listener, "email-code").await.send(&format!(
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {header}\r\nConnection: close\r\n\r\n{BEARER}"
                )).await;
            },
        ).await;
        let mut failure = json!({"message": "native.unavailable", "reason": "throttled"});
        if let Some(seconds) = expected {
            failure["retryAfterSeconds"] = json!(seconds);
        }
        assert_eq!(serde_json::to_value(result.unwrap_err()).unwrap(), failure);
    }
}

#[tokio::test]
async fn classifies_status_without_forwarding_server_error_content() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    for (status, reason, serialized) in [
        ("400 Bad Request", Reason::InvalidInput, "invalidInput"),
        ("408 Request Timeout", Reason::Timeout, "timeout"),
        ("409 Conflict", Reason::Conflict, "conflict"),
        (
            "429 Too Many Requests",
            Reason::Throttled {
                retry_after_seconds: None,
            },
            "throttled",
        ),
        (
            "503 Service Unavailable",
            Reason::Unavailable,
            "unavailable",
        ),
    ] {
        let (result, _) = exchange(
            client.execute(dir.path(), &vault, request_code(ADDRESS)),
            async {
                Call::receive(&listener, "email-code").await.send(&format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BEARER}", BEARER.len()
                )).await;
            },
        ).await;
        let error = result.unwrap_err();
        assert_eq!(error, Failure::from(reason));
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            json!({
                "message": "native.unavailable", "reason": serialized
            })
        );
    }
}

#[tokio::test]
async fn fails_closed_on_storage_error_and_contending_credential_writer() {
    let data = tempfile::tempdir().unwrap();
    let vault = TestVault(data.path().join("missing"));
    let (client, listener) = setup(b"worktree-a").await;
    request_challenge(&client, &listener, data.path(), &vault, ADDRESS, CHALLENGE).await;
    let writer = client.lock(data.path()).unwrap();
    assert_eq!(
        client
            .execute(data.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Busy.into())
    );
    drop(writer);
    assert_eq!(
        client
            .execute(data.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Storage.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}

#[tokio::test]
async fn saved_session_check_reads_current_state_without_waiting_for_exchange() {
    let data = tempfile::tempdir().unwrap();
    let vault = TestVault(data.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let scope = client.account_scope("Person+sync@example.test");
    vault.write(&format!("{scope}:bearer"), &[7; 32]).unwrap();

    for expected in [true, false] {
        let _writer = client.lock(data.path()).unwrap();
        if !expected {
            SessionMarkers::new(data.path(), &scope)
                .begin_sign_out()
                .unwrap();
        }
        assert_eq!(
            client
                .execute(
                    data.path(),
                    &vault,
                    Action::Session {
                        email: ADDRESS.into()
                    },
                )
                .await,
            Ok(Reply::Session {
                has_saved_session: expected
            })
        );
        let expected_emails = if expected {
            vec!["Person+sync@example.test"]
        } else {
            vec![]
        };
        assert_eq!(
            client.saved_accounts(data.path(), &vault, None).unwrap(),
            expected_emails
        );
    }
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}

#[tokio::test]
async fn verifies_only_the_exact_active_address_and_challenge_without_touching_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    assert_eq!(
        client
            .execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Rejected.into())
    );
    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    for action in [
        verify(OTHER_ADDRESS, CHALLENGE),
        verify(ADDRESS, FRESH_CHALLENGE),
    ] {
        assert_eq!(
            client.execute(dir.path(), &vault, action).await,
            Err(Reason::Rejected.into())
        );
    }

    request_challenge(
        &client,
        &listener,
        dir.path(),
        &vault,
        OTHER_ADDRESS,
        FRESH_CHALLENGE,
    )
    .await;
    assert_eq!(
        client
            .execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Rejected.into())
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}

#[tokio::test]
async fn cancellation_discards_in_flight_code_request_and_pending_creation() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let queued = client.prepare(request_code(ADDRESS)).await;
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::Cancel {
                    attempt_id: ATTEMPT_ID
                }
            )
            .await,
        Ok(Reply::Cancelled)
    );
    assert_eq!(
        client.perform(dir.path(), &vault, queued).await,
        Err(Reason::Cancelled.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());

    let (result, cancelled) = exchange(
        client.execute(dir.path(), &vault, request_code(ADDRESS)),
        async {
            let _waiting = Call::receive(&listener, "email-code").await;
            client
                .execute(
                    dir.path(),
                    &vault,
                    Action::Cancel {
                        attempt_id: ATTEMPT_ID,
                    },
                )
                .await
        },
    )
    .await;
    assert_eq!(cancelled, Ok(Reply::Cancelled));
    assert_eq!(result, Err(Reason::Cancelled.into()));
    assert_eq!(
        client
            .execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Rejected.into())
    );

    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    let (result, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::CreationRequired));
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::Cancel {
                    attempt_id: ATTEMPT_ID
                }
            )
            .await,
        Ok(Reply::Cancelled)
    );
    assert_eq!(
        client.execute(dir.path(), &vault, confirm(ADDRESS)).await,
        Err(Reason::Rejected.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}

#[tokio::test]
async fn code_and_creation_ticket_have_independent_local_deadlines() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;

    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    tokio::time::resume();
    assert_eq!(
        client
            .execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE))
            .await,
        Err(Reason::Expired.into())
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(300)).await;
    tokio::time::resume();
    let (rejected, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .send("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        },
    )
    .await;
    assert_eq!(rejected, Err(Reason::Rejected.into()));
    let (result, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(result, Ok(Reply::CreationRequired));
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(350)).await;
    tokio::time::resume();
    let (created, _) = exchange(
        client.execute(dir.path(), &vault, confirm(ADDRESS)),
        async {
            Call::receive(&listener, "confirm-creation")
                .await
                .json(json!({"bearer": BEARER}))
                .await;
        },
    )
    .await;
    assert_eq!(created, Ok(Reply::SignedIn));

    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    let (verified, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(verified, Ok(Reply::CreationRequired));
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    tokio::time::resume();
    assert_eq!(
        client.execute(dir.path(), &vault, confirm(ADDRESS)).await,
        Err(Reason::Expired.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}

#[tokio::test]
async fn device_sign_out_blocks_access_offline_and_resumes_only_the_original_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let (client, listener) = setup(b"profile").await;
    let first = "first@example.test";
    let second = "second@example.test";
    let scope = client.account_scope(first);
    let key = format!("{scope}:bearer");
    for (email, value) in [(first, [1; 32]), (second, [2; 32])] {
        vault
            .write(&format!("{}:bearer", client.account_scope(email)), &value)
            .unwrap();
        client.remember_email(data, email, &*vault).unwrap();
    }
    let idle = RecordSession {
        lock_path: client.lock_path(data),
        markers: SessionMarkers::new(data, &scope),
        bearer_key: key.clone(),
        vault: vault.clone(),
        worker: Arc::new(Semaphore::new(1)),
    };
    assert!(idle.admit().await.is_ok());
    let email = first.to_owned();
    assert_eq!(
        client
            .execute(
                data,
                &*vault,
                Action::SignOut {
                    email: email.clone()
                }
            )
            .await,
        Ok(Reply::SignedOut)
    );
    assert!(matches!(
        idle.admit().await,
        Err(RecordError::SessionExpired)
    ));
    assert_eq!(
        client
            .execute(
                data,
                &*vault,
                Action::SignOutAll {
                    email: email.clone()
                }
            )
            .await,
        Err(Reason::SessionExpired.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
    let (result, ()) = tokio::join!(client.retry_sign_outs(data, &*vault), async {
        drop(Call::receive(&listener, "sign-out").await);
    });
    assert_eq!(result, Err(Reason::RequestFailed));

    let (other, _) = setup(b"another-profile").await;
    other.retry_sign_outs(data, &*vault).await.unwrap();
    let (reopened, listener) = setup(b"profile").await;
    assert_eq!(
        reopened.saved_accounts(data, &*vault, None).unwrap(),
        [second]
    );
    assert_eq!(
        reopened
            .execute(data, &*vault, Action::Session { email })
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    for (status, expected) in [
        ("403 Forbidden", Err(Reason::Rejected)),
        ("401 Unauthorized", Ok(())),
    ] {
        let (result, _) = tokio::join!(reopened.retry_sign_outs(data, &*vault), async {
            let call = Call::receive(&listener, "sign-out").await;
            assert_eq!(call.body, Value::Null);
            assert_eq!(
                call.authorization,
                Some(format!("Bearer {}", "01".repeat(32)))
            );
            call.send(&format!(
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ))
            .await;
        });
        assert_eq!(result, expected);
        assert_eq!(vault.read(&key).unwrap().is_none(), result.is_ok());
    }
    assert_eq!(
        reopened.saved_accounts(data, &*vault, None).unwrap(),
        [second]
    );
    reopened.retry_sign_outs(data, &*vault).await.unwrap();
}

#[tokio::test]
async fn delayed_device_sign_out_cannot_revoke_or_clear_a_replacement_session() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let credentials = tempfile::tempdir().unwrap();
    let vault = TestVault(credentials.path().to_owned());
    let (client, listener) = setup(b"profile").await;
    let email = canonical_email(ADDRESS).unwrap();
    let scope = client.account_scope(&email);
    let key = format!("{scope}:bearer");
    let markers = SessionMarkers::new(data, &scope);
    let sign_out = || Action::SignOut {
        email: email.clone(),
    };
    vault.write(&key, &[3; 32]).unwrap();
    fs::create_dir_all(&markers.device).unwrap();
    assert!(client.execute(data, &vault, sign_out()).await.is_err());
    fs::remove_dir(&markers.device).unwrap();
    assert_eq!(
        client.execute(data, &vault, sign_out()).await,
        Ok(Reply::SignedOut)
    );
    let (result, _) = tokio::join!(client.retry_sign_outs(data, &vault), async {
        let call = Call::receive(&listener, "sign-out").await;
        let _lease = client.lock(data).unwrap();
        markers.save_session(&vault, &key, BEARER).unwrap();
        call.send("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await;
    });
    result.unwrap();
    assert_eq!(
        client.saved_accounts(data, &vault, None).unwrap(),
        std::slice::from_ref(&email)
    );
    assert_eq!(vault.read(&key).unwrap(), Some([0xb1; 32]));
    assert_eq!(
        client.execute(data, &vault, sign_out()).await,
        Ok(Reply::SignedOut)
    );
    // Interrupted sign-in: the vault was updated before the old marker could be removed.
    vault.write(&key, &[5; 32]).unwrap();
    assert_eq!(
        client.retry_sign_outs(data, &vault).await,
        Err(Reason::Storage)
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
    assert_eq!(vault.read(&key).unwrap(), Some([5; 32]));
}

struct RemovalDenied(TestVault);

impl Vault for RemovalDenied {
    fn read(&self, key: &str) -> Result<Option<Secret>, Reason> {
        self.0.read(key)
    }
    fn write(&self, key: &str, secret: &Secret) -> Result<(), Reason> {
        self.0.write(key, secret)
    }
    fn remove(&self, _: &str) -> Result<(), Reason> {
        Err(Reason::Storage)
    }
}

#[tokio::test]
async fn distinguishes_remote_signout_confirmation_from_stale_bearer_and_local_cleanup() {
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = RemovalDenied(TestVault(credentials.path().to_owned()));
    let (client, listener) = setup(b"worktree-a").await;
    let action = || Action::SignOutAll {
        email: ADDRESS.into(),
    };
    let session = || Action::Session {
        email: ADDRESS.into(),
    };

    for (client, listener, statuses) in [
        (
            client,
            listener,
            &["408 Request Timeout", "401 Unauthorized"][..],
        ),
        {
            let (client, listener) = setup(b"worktree-a").await;
            (client, listener, &["204 No Content"][..])
        },
    ] {
        request_challenge(&client, &listener, data.path(), &vault, ADDRESS, CHALLENGE).await;
        let (login, _) = exchange(
            client.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
            async {
                Call::receive(&listener, "verify-code")
                    .await
                    .json(json!({"kind": "signedIn", "bearer": BEARER}))
                    .await;
            },
        )
        .await;
        assert_eq!(login, Ok(Reply::SignedIn));
        for status in statuses {
            let (result, _) = exchange(client.execute(data.path(), &vault, action()), async {
                let call = Call::receive(&listener, "sign-out-all").await;
                assert!(call.authorization.as_deref() == Some(format!("Bearer {BEARER}").as_str()));
                call.send(&format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ))
                .await;
            })
            .await;
            match *status {
                "408 Request Timeout" => {
                    assert_eq!(result, Err(Reason::Timeout.into()));
                    assert_eq!(
                        Client::new(client.http.clone(), b"worktree-a")
                            .execute(data.path(), &vault, session())
                            .await,
                        Ok(Reply::Session {
                            has_saved_session: false
                        })
                    );
                }
                "401 Unauthorized" => assert_eq!(
                    serde_json::to_value(result.unwrap_err()).unwrap(),
                    json!({
                        "message": "native.unavailable", "reason": "sessionExpired", "credentialCleanupPending": true,
                    })
                ),
                "204 No Content" => assert_eq!(
                    serde_json::to_value(result.unwrap()).unwrap(),
                    json!({
                        "kind": "signedOutAll", "credentialCleanupPending": true,
                    })
                ),
                _ => unreachable!(),
            }
        }
        // The stale bearer is still in the vault, but a new client must not offer or send it.
        assert_eq!(fs::read_dir(credentials.path()).unwrap().count(), 2);
        let reopened = Client::new(client.http.clone(), b"worktree-a");
        assert_eq!(
            reopened.execute(data.path(), &vault, session()).await,
            Ok(Reply::Session {
                has_saved_session: false
            })
        );
        assert_eq!(
            reopened.execute(data.path(), &vault, action()).await,
            Err(Reason::SessionExpired.into())
        );
        assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
    }
}

#[tokio::test]
async fn cancel_waits_if_completion_already_started_vault_persistence() {
    let sign_in = std::sync::Arc::new(SignIn::default());
    let token = sign_in.start(ATTEMPT_ID).await;
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Handle::current();
    let writing = tokio::task::spawn_blocking({
        let sign_in = sign_in.clone();
        let token = token.clone();
        move || {
            runtime.block_on(sign_in.complete(&token, |_| {
                started_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap();
                assert!(!token.is_cancelled());
                Ok(Reply::SignedIn)
            }))
        }
    });

    started_rx.await.unwrap();
    let cancel = sign_in.cancel(ATTEMPT_ID);
    tokio::pin!(cancel);
    assert!(futures_util::FutureExt::now_or_never(cancel.as_mut()).is_none());
    release_tx.send(()).unwrap();
    assert_eq!(writing.await.unwrap(), Ok(Reply::SignedIn));
    cancel.await;

    let result = sign_in
        .complete(&token, |_| panic!("cancelled completion must not write"))
        .await;
    assert_eq!(result, Err::<Reply, _>(Reason::Cancelled.into()));
}

#[tokio::test]
async fn dispatched_confirmation_times_out_at_its_local_deadline_and_requires_a_fresh_code() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    request_challenge(&client, &listener, dir.path(), &vault, ADDRESS, CHALLENGE).await;
    let (verified, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(verified, Ok(Reply::CreationRequired));

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(599)).await;
    tokio::time::resume();
    let confirmation = client.execute(dir.path(), &vault, confirm(ADDRESS));
    tokio::pin!(confirmation);
    let response = Call::receive(&listener, "confirm-creation");
    tokio::pin!(response);
    let _call = tokio::select! {
        call = &mut response => call,
        result = &mut confirmation => panic!("confirmation did not dispatch: {result:?}"),
    };
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), &mut confirmation)
            .await
            .unwrap(),
        Err(Reason::Timeout.into())
    );
    tokio::time::resume();
    assert_eq!(
        client.execute(dir.path(), &vault, confirm(ADDRESS)).await,
        Err(Reason::Rejected.into())
    );
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::Session {
                    email: ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    request_challenge(
        &client,
        &listener,
        dir.path(),
        &vault,
        ADDRESS,
        FRESH_CHALLENGE,
    )
    .await;
    let (recovered, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, FRESH_CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "signedIn", "bearer": BEARER}))
                .await;
        },
    )
    .await;
    assert_eq!(recovered, Ok(Reply::SignedIn));
}

#[tokio::test]
async fn sign_out_cannot_dispatch_without_a_pending_marker_and_failed_cleanup_stays_hidden() {
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = RemovalDenied(TestVault(credentials.path().to_owned()));
    let (client, listener) = setup(b"worktree-a").await;
    let action = || Action::SignOutAll {
        email: ADDRESS.into(),
    };
    let scope = client.account_scope("Person+sync@example.test");
    let markers = SessionMarkers::new(data.path(), &scope);
    request_challenge(&client, &listener, data.path(), &vault, ADDRESS, CHALLENGE).await;
    let (login, _) = exchange(
        client.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "signedIn", "bearer": BEARER}))
                .await;
        },
    )
    .await;
    assert_eq!(login, Ok(Reply::SignedIn));

    fs::create_dir(&markers.pending).unwrap();
    assert_eq!(
        client.execute(data.path(), &vault, action()).await,
        Err(Reason::Storage.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
    fs::remove_dir(&markers.pending).unwrap();
    let (result, _) = exchange(client.execute(data.path(), &vault, action()), async {
        let call = Call::receive(&listener, "sign-out-all").await;
        assert!(
            markers.pending.is_file(),
            "pending state must precede dispatch"
        );
        fs::create_dir(&markers.retired).unwrap();
        call.send("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await;
    })
    .await;
    assert_eq!(
        result,
        Ok(Reply::SignedOutAll {
            credential_cleanup_pending: true
        })
    );
    assert_eq!(fs::read_dir(credentials.path()).unwrap().count(), 2);
    fs::remove_dir(&markers.retired).unwrap();
    drop(client);

    let (reopened, _) = setup(b"worktree-a").await;
    assert_eq!(
        reopened
            .execute(
                data.path(),
                &vault,
                Action::Session {
                    email: ADDRESS.into()
                }
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
}

#[test]
fn cancel_and_code_request_require_the_dialog_uuid_over_ipc() {
    for action in [
        json!({"action": "cancel"}),
        json!({"action": "requestCode", "email": ADDRESS}),
        json!({"action": "cancel", "attemptId": "not-a-uuid"}),
    ] {
        assert!(serde_json::from_value::<Action>(action).is_err());
    }
    let code = json!({"action": "requestCode", "email": ADDRESS, "attemptId": ATTEMPT_ID});
    assert!(matches!(serde_json::from_value::<Action>(code).unwrap(),
        Action::RequestCode { attempt_id, .. } if attempt_id == ATTEMPT_ID));
    let cancel = json!({"action": "cancel", "attemptId": ATTEMPT_ID});
    assert!(matches!(serde_json::from_value::<Action>(cancel).unwrap(),
        Action::Cancel { attempt_id } if attempt_id == ATTEMPT_ID));
}

#[tokio::test]
async fn stale_dialog_cancel_does_not_invalidate_the_replacement_during_dispatch() {
    const REPLACEMENT: uuid::Uuid = uuid::uuid!("e08b364f-eb56-4da9-be39-9282efb825e5");
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    request_challenge(
        &client,
        &listener,
        dir.path(),
        &vault,
        OTHER_ADDRESS,
        CHALLENGE,
    )
    .await;

    let (result, _) = exchange(
        client.execute(
            dir.path(),
            &vault,
            Action::RequestCode {
                email: ADDRESS.into(),
                attempt_id: REPLACEMENT,
            },
        ),
        async {
            let call = Call::receive(&listener, "email-code").await;
            assert_eq!(
                client
                    .execute(
                        dir.path(),
                        &vault,
                        Action::Cancel {
                            attempt_id: ATTEMPT_ID
                        }
                    )
                    .await,
                Ok(Reply::Cancelled)
            );
            call.json(json!({"challengeId": FRESH_CHALLENGE})).await;
        },
    )
    .await;
    assert_eq!(
        result,
        Ok(Reply::CodeSent {
            challenge_id: FRESH_CHALLENGE.into()
        })
    );

    let (verified, _) = exchange(
        client.execute(dir.path(), &vault, verify(ADDRESS, FRESH_CHALLENGE)),
        async {
            Call::receive(&listener, "verify-code")
                .await
                .json(json!({"kind": "creationRequired", "ticket": TICKET}))
                .await;
        },
    )
    .await;
    assert_eq!(verified, Ok(Reply::CreationRequired));
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::Cancel {
                    attempt_id: REPLACEMENT
                }
            )
            .await,
        Ok(Reply::Cancelled)
    );
    assert_eq!(
        client
            .execute(
                dir.path(),
                &vault,
                Action::ConfirmCreation {
                    email: ADDRESS.into(),
                    challenge_id: FRESH_CHALLENGE.into()
                }
            )
            .await,
        Err(Reason::Rejected.into())
    );
    assert!(futures_util::FutureExt::now_or_never(listener.accept()).is_none());
}
