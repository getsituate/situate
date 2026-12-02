use std::{future::Future, path::PathBuf};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

use super::*;

const CHALLENGE: &str = "0123456789abcdef0123456789abcdef";
const FRESH_CHALLENGE: &str = "fedcba9876543210fedcba9876543210";
const TICKET: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";
const BEARER: &str = "b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1";
const ADDRESS: &str = "  Person+sync@EXAMPLE.TEST  ";
const OTHER_ADDRESS: &str = "person+sync@example.test";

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
    let http = LocalHttp::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    (Client::new(http, worktree), listener)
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

#[tokio::test]
async fn lost_creation_reply_reopens_with_same_continuity_at_new_port() {
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = TestVault(credentials.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let (response, _) = exchange(
        client.execute(
            data.path(),
            &vault,
            Action::RequestCode {
                email: ADDRESS.into(),
            },
        ),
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
        reopened.execute(
            data.path(),
            &vault,
            Action::RequestCode {
                email: ADDRESS.into(),
            },
        ),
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
        LocalHttp::new(&format!("http://{}", restarted.local_addr().unwrap())).unwrap(),
        b"worktree-a",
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
    assert_eq!(result, Ok(Reply::SignedOutAll));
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
async fn rejects_nonlocal_endpoints_and_non_synthetic_accounts() {
    for url in [
        "",
        "http://127.0.0.1",
        "http://127.0.0.1:0",
        "http://127.0.0.1:65536",
        "http://127.0.0.1:123/",
        "http://127.0.0.1:123/v1",
        "http://127.0.0.1:123?x",
        "http://127.0.0.1:123#x",
        "http://user@127.0.0.1:123",
        "http://127.0.0.1:123@localhost",
        "http://127.0.0.2:123",
        "http://127.1:123",
        "http://localhost:123",
        "http://[::1]:123",
        "https://127.0.0.1:123",
        " http://127.0.0.1:123",
        "http://127.0.0.1:+123",
    ] {
        assert!(LocalHttp::new(url).is_none(), "accepted {url}");
    }
    let http = LocalHttp::new("http://127.0.0.1:123").unwrap();
    let request = http
        .request(Method::POST, "//elsewhere.example.test:999/some/path")
        .build()
        .unwrap();
    assert_eq!(request.url().host_str(), Some("127.0.0.1"));
    assert_eq!(request.url().port(), Some(123));
    for invalid in [
        "Person@example.org",
        "Person@example.test.evil",
        "Person..two@example.test",
        "@example.test",
        "Person@exaMple.test.",
    ] {
        assert_eq!(canonical_email(invalid), Err(Reason::InvalidInput));
    }
}

#[tokio::test]
async fn refuses_redirect_and_caps_responses_even_with_no_declared_length() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    let wrong = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (result, _) = exchange(client.execute(dir.path(), &vault, verify(ADDRESS, CHALLENGE)), async {
        Call::receive(&listener, "verify-code").await.send(&format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", wrong.local_addr().unwrap()
        )).await;
    }).await;
    assert_eq!(result, Err(Reason::InvalidResponse.into()));
    assert!(futures_util::FutureExt::now_or_never(wrong.accept()).is_none());
    let bytes = format!("{}{}", json!({"challengeId": CHALLENGE}), " ".repeat(4097));
    let (result, _) = exchange(
        client.execute(
            dir.path(),
            &vault,
            Action::RequestCode {
                email: ADDRESS.into(),
            },
        ),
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
async fn classifies_status_without_forwarding_server_error_content() {
    let dir = tempfile::tempdir().unwrap();
    let vault = TestVault(dir.path().to_owned());
    let (client, listener) = setup(b"worktree-a").await;
    for (status, reason, serialized) in [
        ("400 Bad Request", Reason::InvalidInput, "invalidInput"),
        ("408 Request Timeout", Reason::Timeout, "timeout"),
        ("409 Conflict", Reason::Conflict, "conflict"),
        ("429 Too Many Requests", Reason::Throttled, "throttled"),
        (
            "503 Service Unavailable",
            Reason::Unavailable,
            "unavailable",
        ),
    ] {
        let (result, _) = exchange(
            client.execute(dir.path(), &vault, Action::RequestCode { email: ADDRESS.into() }),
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
