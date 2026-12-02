use std::process::Stdio;

use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{Duration, timeout},
};

use super::*;

struct TlsFixture {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl TlsFixture {
    fn start(directory: &Path) -> Self {
        let mut child = Command::new("python3")
            .args(["-u", "-c", include_str!("tls_fixture.py")])
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start local TLS fixture (requires Python 3 and OpenSSL CLI)");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }

    async fn read(&mut self) -> Value {
        let mut line = String::new();
        let bytes = timeout(Duration::from_secs(8), self.output.read_line(&mut line))
            .await
            .expect("TLS fixture response deadline")
            .unwrap();
        assert_ne!(bytes, 0, "TLS fixture closed its output");
        serde_json::from_str(&line).expect("TLS fixture result")
    }

    async fn run(
        &mut self,
        mode: &str,
        operation: impl Future<Output = Result<Reply, Failure>>,
    ) -> (Result<Reply, Failure>, Value) {
        self.input
            .write_all(format!("{mode}\n").as_bytes())
            .await
            .unwrap();
        tokio::join!(operation, self.read())
    }

    async fn stop(self) {
        let Self {
            mut child, input, ..
        } = self;
        drop(input);
        assert!(
            timeout(Duration::from_secs(4), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

async fn request_tls_challenge(
    fixture: &mut TlsFixture,
    mode: &str,
    client: &Client,
    data: &Path,
    vault: &TestVault,
) {
    let (result, observed) = fixture
        .run(
            mode,
            client.execute(
                data,
                vault,
                Action::RequestCode {
                    email: ADDRESS.into(),
                },
            ),
        )
        .await;
    assert_eq!(
        result,
        Ok(Reply::CodeSent {
            challenge_id: CHALLENGE.into()
        })
    );
    assert_eq!(observed, json!({"accountRequest": true}));
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn captured_tls_rejects_plaintext_and_wrong_ca_on_port_reuse() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = TestVault(credentials.path().to_owned());
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let port = launch["port"].as_u64().unwrap();
    let url = format!("https://127.0.0.1:{port}");
    let authority_a = launch["a"].as_str().unwrap();
    let authority_b = launch["b"].as_str().unwrap();
    assert_ne!(authority_a, authority_b);

    let captured_a = LocalHttp::from_handoff(Some(&url), Some(authority_a)).unwrap();
    let absolute_path = captured_a
        .request(Method::POST, "//elsewhere.example.test:999/some/path")
        .build()
        .unwrap();
    assert_eq!(absolute_path.url().scheme(), "https");
    assert_eq!(absolute_path.url().host_str(), Some("127.0.0.1"));
    assert_eq!(
        absolute_path.url().port(),
        Some(u16::try_from(port).unwrap())
    );

    let client_a = Client::new(captured_a, b"worktree-a");
    request_tls_challenge(&mut fixture, "a code", &client_a, data.path(), &vault).await;
    let (result, observed) = fixture
        .run(
            "a verify",
            client_a.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        )
        .await;
    assert_eq!(result, Ok(Reply::SignedIn));
    assert_eq!(
        observed,
        json!({"accountRequest": true, "sameContinuity": true})
    );

    request_tls_challenge(&mut fixture, "a code", &client_a, data.path(), &vault).await;
    let (result, observed) = fixture
        .run(
            "plain verify",
            client_a.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        )
        .await;
    assert_eq!(result, Err(Reason::RequestFailed.into()));
    assert_eq!(observed, json!({"clientHello": true}));

    request_tls_challenge(&mut fixture, "a code", &client_a, data.path(), &vault).await;
    let (result, observed) = fixture
        .run(
            "b verify",
            client_a.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        )
        .await;
    assert_eq!(result, Err(Reason::RequestFailed.into()));
    assert_eq!(
        observed,
        json!({"accountRequest": false, "unknownCa": true})
    );

    let captured_b = LocalHttp::from_handoff(Some(&url), Some(authority_b)).unwrap();
    let client_b = Client::new(captured_b, b"worktree-a");
    request_tls_challenge(&mut fixture, "b code", &client_b, data.path(), &vault).await;
    let (result, observed) = fixture
        .run(
            "b verify",
            client_b.execute(data.path(), &vault, verify(ADDRESS, CHALLENGE)),
        )
        .await;
    assert_eq!(result, Ok(Reply::SignedIn));
    assert_eq!(
        observed,
        json!({"accountRequest": true, "sameContinuity": true})
    );
    fixture.stop().await;
}
