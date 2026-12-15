use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

struct Synthetic;

fn grant() -> HttpGrant {
    HttpGrant {
        access: "private-access".into(),
        refresh: Some("private-refresh".into()),
    }
}

impl Grants for Synthetic {
    async fn binding(&self, connection: &str, url: &url::Url) -> Result<String, String> {
        assert_eq!(connection, "account");
        if url.origin().ascii_serialization() != "https://api.example" {
            return Err(INVALID.into());
        }
        Ok("snapshot".into())
    }

    async fn grant(
        &self,
        connection: &str,
        url: &url::Url,
        expected: Option<&str>,
    ) -> Result<HttpGrant, String> {
        let binding = self.binding(connection, url).await?;
        if expected.is_some_and(|expected| expected != binding) {
            return Err(INVALID.into());
        }
        Ok(grant())
    }
}

async fn body(state: &State, response: &Value, fixtures: Option<&Responses>) -> Vec<u8> {
    let mut bytes = vec![];
    let input = json!({"action":"read","input":{"id":response["id"]}});
    loop {
        let chunk = state
            .run(input.clone(), fixtures, &Synthetic)
            .await
            .unwrap();
        if chunk.is_null() {
            break;
        }
        let block = STANDARD.decode(chunk.as_str().unwrap()).unwrap();
        assert!(!block.is_empty() && block.len() <= LIMIT);
        bytes.extend(block);
    }
    assert_eq!(
        state.run(input, fixtures, &Synthetic).await.unwrap_err(),
        INVALID
    );
    bytes
}

async fn call(state: &State, action: &str, input: Value) -> Result<Value, String> {
    state
        .run(json!({"action":action,"input":input}), None, &Synthetic)
        .await
}

async fn listener() -> (TcpListener, String) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    (socket, url)
}

async fn read_headers(socket: &TcpListener, first_line: &str) -> BufReader<tokio::net::TcpStream> {
    capture_headers(socket, first_line).await.0
}

async fn capture_headers(
    socket: &TcpListener,
    first_line: &str,
) -> (BufReader<tokio::net::TcpStream>, Vec<String>) {
    let mut headers = Vec::new();
    let (stream, _) = tokio::time::timeout(std::time::Duration::from_secs(5), socket.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line.trim_end(), first_line);
    loop {
        line.clear();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        headers.push(line.trim_end().to_ascii_lowercase());
    }
    (stream, headers)
}

async fn accept(socket: &TcpListener, first_line: &str, expected: &[u8]) -> tokio::net::TcpStream {
    let mut stream = read_headers(socket, first_line).await;
    let mut input = vec![0; expected.len()];
    stream.read_exact(&mut input).await.unwrap();
    assert!(input == expected);
    stream.into_inner()
}

async fn serve(socket: &TcpListener, first_line: &str, expected: &[u8], reply: &str, body: &[u8]) {
    let mut stream = accept(socket, first_line, expected).await;
    if reply.is_empty() {
        return;
    }
    stream
        .write_all(
            format!(
                "HTTP/1.1 {reply}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    stream.write_all(body).await.unwrap();
}

#[tokio::test]
async fn dav_text_and_binary_keep_repeated_headers_and_non_success_status() {
    let (socket, url) = listener().await;
    for (content, encoded) in [("é".as_bytes(), "w6k="), (&[255, 0][..], "/wA=")] {
        let state = State::default();
        let (result, _) = tokio::join!(
            call(
                &state,
                "openDownload",
                json!({"url":url,"method":"PROPFIND","headers":{"Depth":"1"},"bodyBase64":encoded})
            ),
            serve(
                &socket,
                "PROPFIND / HTTP/1.1",
                content,
                "409 Conflict\r\nX-Test: first\r\nx-test: second",
                content
            )
        );
        let response = result.unwrap();
        assert_eq!(response["status"], 409);
        assert_eq!(response["headers"]["x-test"], json!(["first", "second"]));
        assert_eq!(body(&state, &response, None).await, content);
    }
}

#[tokio::test]
async fn redirects_are_opt_in_same_origin_and_read_only() {
    let (socket, url) = listener().await;
    let (other, foreign) = listener().await;
    let state = State::default();
    let redirect = "307 Temporary Redirect\r\nLocation: /next";
    let (result, _) = tokio::join!(
        call(&state, "openDownload", json!({"url":url,"method":"MOVE"})),
        serve(&socket, "MOVE / HTTP/1.1", &[], redirect, &[])
    );
    assert_eq!(result.unwrap()["status"], 307);
    let (result, _) = tokio::join!(
        call(&state, "openDownload", json!({"url":url})),
        serve(&socket, "GET / HTTP/1.1", &[], redirect, &[])
    );
    assert_eq!(result.unwrap()["status"], 307);
    let input =
        json!({"url":url,"followSameOrigin":true,"headers":{"Authorization":"Bearer synthetic"}});
    let (result, _) = tokio::join!(call(&state, "openDownload", input.clone()), async {
        serve(&socket, "GET / HTTP/1.1", &[], redirect, &[]).await;
        serve(&socket, "GET /next HTTP/1.1", &[], "200 OK", b"ok").await;
    });
    assert_eq!(body(&state, &result.unwrap(), None).await, b"ok");
    let blocked = format!("302 Found\r\nLocation: {foreign}");
    let (result, _) = tokio::join!(
        call(&state, "openDownload", input),
        serve(&socket, "GET / HTTP/1.1", &[], &blocked, &[])
    );
    assert_eq!(result.unwrap_err(), FAILED);
    assert!(futures_util::poll!(Box::pin(other.accept())).is_pending());
}

#[tokio::test]
async fn larger_upload_sends_once_and_download_streams_across_invocation_calls() {
    let (socket, url) = listener().await;
    let state = State::default();
    let bytes = vec![255; LIMIT + 1];
    let id = call(&state, "openUpload", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    for chunk in bytes.chunks(LIMIT) {
        call(
            &state,
            "write",
            json!({"id":id,"chunk":STANDARD.encode(chunk)}),
        )
        .await
        .unwrap();
    }
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
    let (result, _) = tokio::join!(
        call(&state, "finish", json!({"id":id})),
        serve(
            &socket,
            "PUT / HTTP/1.1",
            &bytes,
            "201 Created\r\nETag: v1",
            &[255]
        )
    );
    let response = result.unwrap();
    assert_eq!(body(&state, &response, None).await, [255]);
    assert_eq!(response["headers"]["etag"], json!(["v1"]));
    assert!(call(&state, "finish", json!({"id":id})).await.is_err());
    let (download, _) = tokio::join!(
        async {
            let result = call(&state, "openDownload", json!({"url":url}))
                .await
                .unwrap();
            let handle = json!({"id":result["id"]});
            assert!(
                call(&State::default(), "read", handle.clone())
                    .await
                    .is_err()
            );
            let mut output = Vec::new();
            while let Value::String(chunk) = call(&state, "read", handle.clone()).await.unwrap() {
                let data = STANDARD.decode(chunk).unwrap();
                assert!(!data.is_empty() && data.len() <= LIMIT);
                output.extend(data);
            }
            assert!(call(&state, "read", handle).await.is_err());
            output
        },
        serve(&socket, "GET / HTTP/1.1", &[], "200 OK", &bytes)
    );
    assert!(download == bytes);
}

#[tokio::test]
async fn fragmented_download_crosses_32_mib_in_bounded_reads() {
    let (socket, url) = listener().await;
    let state = State::default();
    let server = async {
        let mut stream = accept(&socket, "GET / HTTP/1.1", &[]).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        for index in 0..33_u8 {
            slow_fragment().await;
            let frame = [b"1000\r\n".as_slice(), &[index; 4096], b"\r\n"].concat();
            for _ in 0..256 {
                stream.write_all(&frame).await.unwrap();
            }
        }
        stream.write_all(b"0\r\n\r\n").await.unwrap();
    };
    let client = async {
        let result = call(&state, "openDownload", json!({"url":url}))
            .await
            .unwrap();
        let handle = json!({"id":result["id"]});
        let mut received = 0;
        while let Value::String(chunk) = call(&state, "read", handle.clone()).await.unwrap() {
            let bytes = STANDARD.decode(chunk).unwrap();
            assert!(!bytes.is_empty() && bytes.len() <= LIMIT);
            assert!(
                bytes
                    .iter()
                    .enumerate()
                    .all(|(i, &byte)| usize::from(byte) == (received + i) / LIMIT)
            );
            received += bytes.len();
        }
        assert_eq!(received, 33 * LIMIT);
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn truncated_download_fails_instead_of_signalling_eof() {
    let (socket, url) = listener().await;
    let state = State::default();
    let server = async {
        let mut stream = accept(&socket, "GET / HTTP/1.1", &[]).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nshort")
            .await
            .unwrap();
    };
    let client = async {
        let result = call(&state, "openDownload", json!({"url":url}))
            .await
            .unwrap();
        let handle = json!({"id":result["id"]});
        loop {
            match call(&state, "read", handle.clone()).await {
                Ok(Value::String(_)) => continue,
                outcome => {
                    assert_eq!(outcome.unwrap_err(), FAILED);
                    break;
                }
            }
        }
        assert_eq!(call(&state, "read", handle).await.unwrap_err(), INVALID);
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn empty_staged_upload_sends_an_explicit_zero_length() {
    let state = State::default();
    let (socket, url) = listener().await;
    let id = call(&state, "openUpload", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let (result, _) = tokio::join!(call(&state, "finish", json!({"id":id})), async {
        let (mut peer, headers) = capture_headers(&socket, "PUT / HTTP/1.1").await;
        assert!(headers.iter().any(|line| line == "content-length: 0"));
        peer.get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    });
    assert_eq!(body(&state, &result.unwrap(), None).await, b"ok");
}

#[tokio::test]
async fn aborted_and_failed_writes_cannot_be_replayed() {
    let (socket, url) = listener().await;
    let state = State::default();
    for action in ["abort", "write"] {
        let id = call(&state, "openUpload", json!({"url":url,"method":"PUT"}))
            .await
            .unwrap();
        call(&state, "write", json!({"id":id,"chunk":"AQ=="}))
            .await
            .unwrap();
        let mut input = json!({"id":id});
        if action == "write" {
            input["chunk"] = json!("!");
        }
        assert_eq!(call(&state, action, input).await.is_ok(), action == "abort");
        assert!(call(&state, "finish", json!({"id":id})).await.is_err());
    }
    let id = call(&state, "openUpload", json!({"url":url,"method":"POST"}))
        .await
        .unwrap();
    call(&state, "write", json!({"id":id,"chunk":"AQ=="}))
        .await
        .unwrap();
    let (result, _) = tokio::join!(
        call(&state, "finish", json!({"id":id})),
        serve(&socket, "POST / HTTP/1.1", &[1], "", &[])
    );
    assert_eq!(result.unwrap_err(), UNCERTAIN);
    assert!(call(&state, "finish", json!({"id":id})).await.is_err());
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}

#[tokio::test]
async fn only_writes_with_a_lost_status_are_uncertain() {
    let state = State::default();
    let (socket, url) = listener().await;
    for (method, expected) in [
        ("PUT", UNCERTAIN),
        ("ACL", UNCERTAIN),
        ("Provider-Sync", UNCERTAIN),
        ("GET", FAILED),
        ("SEARCH", FAILED),
    ] {
        let (result, _) = tokio::join!(
            call(&state, "openDownload", json!({"url":url,"method":method})),
            async {
                let mut peer = accept(&socket, &format!("{method} / HTTP/1.1"), &[]).await;
                peer.write_all(b"HTTP/1.1 200 OK\r\nX-Test: \xff\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .unwrap();
            }
        );
        assert_eq!(result.unwrap_err(), expected);
    }
    let (response, _) = tokio::join!(
        call(&state, "openDownload", json!({"url":url,"method":"POST"})),
        async {
            let mut peer = accept(&socket, "POST / HTTP/1.1", &[]).await;
            peer.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\n")
                .await
                .unwrap();
        }
    );
    let response = response.unwrap();
    assert_eq!(response["status"], 201);
    assert_eq!(
        call(&state, "read", json!({"id":response["id"]}))
            .await
            .unwrap_err(),
        FAILED
    );
    assert!(!state.stop());
}

#[tokio::test]
async fn failed_connections_are_not_lost_write_outcomes() {
    let state = State::default();
    let input = json!({"url":"http://127.0.0.1:0/","method":"POST"});
    assert_eq!(
        call(&state, "openDownload", input.clone())
            .await
            .unwrap_err(),
        FAILED
    );
    for (open, finish) in [("openUpload", "finish"), ("openStream", "finishStream")] {
        let id = call(&state, open, input.clone()).await.unwrap();
        assert_eq!(
            call(&state, finish, json!({"id":id})).await.unwrap_err(),
            FAILED
        );
    }
    assert!(state.active.lock().unwrap().is_empty());
    assert!(!state.stop());
}

#[tokio::test]
async fn checks_use_only_synthetic_responses_and_bound_redirects() {
    let (socket, url) = listener().await;
    let state = State::default();
    let mut fixtures = Responses::new();
    let request = json!({"action":"openDownload","input":{"url":url,"followSameOrigin":true}});
    assert_eq!(
        state
            .run(request.clone(), Some(&fixtures), &Synthetic)
            .await
            .unwrap_err(),
        BLOCKED
    );
    fixtures.insert(
        format!("HTTP GET {url}"),
        HttpFixture {
            status: 302,
            body: json!({"headers":{"Location":["/"]},"bodyBase64":""}).to_string(),
        },
    );
    assert_eq!(
        state
            .run(request.clone(), Some(&fixtures), &Synthetic)
            .await
            .unwrap_err(),
        FAILED
    );
    fixtures.insert(
        format!("HTTP GET {url}"),
        HttpFixture {
            status: 207,
            body: json!({"headers":{"ETag":["v2"]},"bodyBase64":"b2s="}).to_string(),
        },
    );
    let response = state
        .run(request, Some(&fixtures), &Synthetic)
        .await
        .unwrap();
    assert_eq!(response["status"], 207);
    assert_eq!(response["headers"], json!({"etag":["v2"]}));
    assert_eq!(body(&state, &response, Some(&fixtures)).await, b"ok");
    let abort = json!({"action":"abort","input":{"id":response["id"]}});
    assert!(
        state
            .run(abort, Some(&fixtures), &Synthetic)
            .await
            .unwrap()
            .is_null()
    );
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}

#[tokio::test]
async fn oauth_rejects_conflicting_auth_and_untrusted_targets_before_sending() {
    let state = State::default();
    let url = "https://api.example/resource";
    let auth = json!({"type":"oauth","connection":"account"});
    let fixtures = Responses::new();
    for input in [
        json!({"url":"http://api.example","auth":auth}),
        json!({"url":"https://api.example:444","auth":auth}),
        json!({"url":url,"auth":auth,"followSameOrigin":true}),
        json!({"url":url,"auth":auth,"headers":{"aUthOrization":"other"}}),
        json!({"url":url,"auth":auth,"headers":{"Cookie":"other"}}),
        json!({"url":url,"auth":auth,"headers":{"aCCept-Encoding":"identity"}}),
        json!({"url":url,"auth":auth,"headers":{"Proxy-Authorization":"other"}}),
        json!({"url":url,"auth":{"type":"oauth","connection":"account","token":"other"}}),
        json!({"url":url,"auth":null}),
    ] {
        let request = json!({"action":"openDownload","input":input});
        assert_eq!(
            state
                .run(request, Some(&fixtures), &Synthetic)
                .await
                .unwrap_err(),
            INVALID
        );
    }
    assert!(state.active.lock().unwrap().is_empty());
}

#[tokio::test]
async fn oauth_rejects_encoded_responses_and_echoes_across_all_paths() {
    let state = State::default();
    let url = "https://api.example/resource";
    let input =
        json!({"url":url,"method":"PROPPATCH","auth":{"type":"oauth","connection":"account"}});
    for (open, finish) in [
        ("openDownload", None),
        ("openUpload", Some("finish")),
        ("openStream", Some("finishStream")),
    ] {
        for fixture in [
            json!({"headers":{"X-Trace":["ok","Bearer private-access"]},"bodyBase64":""}),
            json!({"headers":{"Transfer-Encoding":["gzip, chunked"]},"bodyBase64":""}),
            json!({"headers":{"Transfer-Encoding":["gzip","chunked"]},"bodyBase64":""}),
            json!({"headers":{"Content-Encoding":["identity","gzip"]},"bodyBase64":""}),
            json!({"headers":{"Content-Encoding":["br, identity"]},"bodyBase64":""}),
            json!({"headers":{"X-Private-Refresh":["ok"]},"bodyBase64":""}),
            json!({"bodyBase64":STANDARD.encode(b"echo private-refresh!")}),
        ] {
            let fixtures = Responses::from([(
                format!("HTTP PROPPATCH {url}"),
                HttpFixture {
                    status: 401,
                    body: fixture.to_string(),
                },
            )]);
            let opened = state
                .run(
                    json!({"action":open,"input":input}),
                    Some(&fixtures),
                    &Synthetic,
                )
                .await;
            let response = if let Some(action) = finish {
                state
                    .run(
                        json!({"action":action,"input":{"id":opened.unwrap()}}),
                        Some(&fixtures),
                        &Synthetic,
                    )
                    .await
            } else {
                opened
            };
            assert_eq!(response.unwrap_err(), "native.plugins.oauthFailed");
            assert!(state.active.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn staged_upload_rechecks_the_original_binding_before_sending() {
    struct Account(Option<&'static str>);
    impl Grants for Account {
        async fn binding(&self, connection: &str, url: &url::Url) -> Result<String, String> {
            assert_eq!(connection, "account");
            assert_eq!(url.as_str(), "https://api.example/resource");
            self.0
                .map(str::to_owned)
                .ok_or_else(|| "native.plugins.credentialMissing".into())
        }
        async fn grant(
            &self,
            connection: &str,
            url: &url::Url,
            expected: Option<&str>,
        ) -> Result<HttpGrant, String> {
            assert_eq!(expected, Some("original"));
            let current = self.binding(connection, url).await?;
            if expected != Some(current.as_str()) {
                return Err(INVALID.into());
            }
            Ok(grant())
        }
    }

    let state = State::default();
    let fixtures = Responses::from([(
        "HTTP PUT https://api.example/resource".into(),
        HttpFixture {
            status: 201,
            body: json!({"headers":{"Content-Encoding":["Identity"],"Transfer-Encoding":["Chunked"]},"bodyBase64":"b2s="})
                .to_string(),
        },
    )]);
    let open = json!({"action":"openUpload","input":{"url":"https://api.example/resource","method":"PUT","auth":{"type":"oauth","connection":"account"}}});
    for (account, error) in [
        (None, Some("native.plugins.credentialMissing")),
        (Some("changed"), Some(INVALID)),
        (Some("original"), None),
    ] {
        let id = state
            .run(open.clone(), Some(&fixtures), &Account(Some("original")))
            .await
            .unwrap();
        state
            .run(
                json!({"action":"write","input":{"id":id,"chunk":"YQ=="}}),
                Some(&fixtures),
                &Account(None),
            )
            .await
            .unwrap();
        let finish = json!({"action":"finish","input":{"id":id}});
        let result = state.run(finish, Some(&fixtures), &Account(account)).await;
        if let Some(error) = error {
            assert_eq!(result.unwrap_err(), error);
        } else {
            assert_eq!(body(&state, &result.unwrap(), Some(&fixtures)).await, b"ok");
        }
        assert!(state.active.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn fragmented_echo_never_releases_the_matching_prefix_and_eof_flushes_safe_bytes() {
    for suffix in [b"access".as_slice(), b"refresh", b""] {
        let (socket, url) = listener().await;
        let target = Target::new(
            url,
            "GET".into(),
            BTreeMap::new(),
            false,
            default_idle_ms(),
            Dispatch::default(),
        )
        .unwrap();
        let (download, mut peer) = tokio::join!(target.send(vec![], None), async {
            let mut peer = accept(&socket, "GET / HTTP/1.1", &[]).await;
            peer.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nsafe:private-")
                .await
                .unwrap();
            peer
        });
        let state = State::default();
        let response = state
            .reserve(false)
            .unwrap()
            .download(download.unwrap().protect(Some(grant())).unwrap())
            .unwrap();
        let handle = json!({"id":response["id"]});
        let mut safe = vec![];
        while safe.len() < 5 {
            let block = call(&state, "read", handle.clone()).await.unwrap();
            safe.extend(STANDARD.decode(block.as_str().unwrap()).unwrap());
        }
        assert_eq!(safe, b"safe:");
        peer.write_all(suffix).await.unwrap();
        peer.shutdown().await.unwrap();
        if suffix.is_empty() {
            assert_eq!(body(&state, &response, None).await, b"private-");
        } else {
            assert_eq!(
                call(&state, "read", handle).await.unwrap_err(),
                "native.plugins.oauthFailed"
            );
        }
        assert!(state.active.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn method_and_timeout_constraints_apply_to_every_request_path() {
    let state = State::default();
    let (_socket, url) = listener().await;
    for action in ["openDownload", "openStream", "openUpload"] {
        for method in [
            "", "cOnNeCt", "trace", "Track", "PRI", "X Y", "X/Y", "X\r\n",
        ] {
            assert_eq!(
                call(&state, action, json!({"url":url,"method":method}))
                    .await
                    .unwrap_err(),
                INVALID
            );
        }
        for options in [
            json!({"url":url,"method":"BIND","headers":{"X_HTTP_Method_Override":"CONNECT"}}),
            json!({"url":url,"method":"ACL","idleTimeoutMs":0}),
            json!({"url":url,"method":"ACL","idleTimeoutMs":3_600_001}),
            json!({"url":url,"method":"ACL","idleTimeoutMs":1.5}),
        ] {
            assert_eq!(call(&state, action, options).await.unwrap_err(), INVALID);
        }
    }
    for action in ["openStream", "openUpload"] {
        for method in ["GET", "head"] {
            assert_eq!(
                call(&state, action, json!({"url":url,"method":method}))
                    .await
                    .unwrap_err(),
                INVALID
            );
        }
    }
}

#[tokio::test]
async fn invalid_arguments_never_reach_the_transport() {
    let state = State::default();
    let url = "http://127.0.0.1/";
    for input in [
        json!({"url":url,"body":"legacy"}),
        json!({"url":url,"bodyBase64":"YQ=="}),
        json!({"url":"file:///path"}),
        json!({"url":"https://user:pass@example.invalid"}),
        json!({"url":url,"method":"CONNECT"}),
        json!({"url":url,"method":"TRACE"}),
        json!({"url":url,"method":"X-Read","followSameOrigin":true}),
        json!({"url":url,"method":"POST","followSameOrigin":true}),
        json!({"url":url,"headers":{"Host":"wrong"}}),
        json!({"url":url,"headers":{"Upgrade":"websocket"}}),
        json!({"url":url,"headers":{"X-HTTP-Method-Override":"CONNECT"}}),
        json!({"url":url,"headers":{"X-Test":"\r\n"}}),
        json!({"url":url,"extra":1}),
    ] {
        assert_eq!(
            call(&state, "openDownload", input).await.unwrap_err(),
            INVALID
        );
    }
    assert_eq!(
        call(&state, "openDownload", json!({"url":url,"bodyBase64":"!"}))
            .await
            .unwrap_err(),
        INVALID
    );
    assert_eq!(
        call(
            &state,
            "openUpload",
            json!({"url":url,"method":"PUT","size":1})
        )
        .await
        .unwrap_err(),
        INVALID
    );
    assert_eq!(
        call(
            &state,
            "openDownload",
            json!({"url":url,"bodyBase64":STANDARD.encode(vec![0;LIMIT+1])})
        )
        .await
        .unwrap_err(),
        TOO_LARGE
    );
}

#[tokio::test]
async fn stop_discards_pending_transfer_and_blocks_reuse() {
    let state = State::default();
    let input = json!({"url":"http://127.0.0.1/","method":"PUT"});
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(call(&state, "openUpload", input.clone()).await.unwrap());
    }
    assert_eq!(
        call(&state, "openUpload", input.clone()).await.unwrap_err(),
        TOO_LARGE
    );
    call(&state, "abort", json!({"id":ids[0]})).await.unwrap();
    let id = call(&state, "openUpload", input).await.unwrap();
    assert_ne!(id, ids[0]);
    call(&state, "write", json!({"id":ids[1],"chunk":"AQ=="}))
        .await
        .unwrap();
    state.stop();
    assert_eq!(
        call(&state, "finish", json!({"id":id})).await.unwrap_err(),
        CANCELLED
    );
    assert!(state.active.lock().unwrap().is_empty());
}

async fn slow_fragment() {
    // Advance the deadline clock without auto-advancing it during socket or file I/O.
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    tokio::time::resume();
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
}

#[tokio::test]
async fn slow_headers_reset_the_deadline_and_preserve_the_request_target() {
    let (socket, url) = listener().await;
    let state = State::default();
    let server = async {
        let mut stream = accept(&socket, "GET /a%20b?q=2 HTTP/1.1", &[]).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nX-Long: ")
            .await
            .unwrap();
        for _ in 0..24 {
            slow_fragment().await;
            stream.write_all(b"x").await.unwrap();
        }
        stream
            .write_all(b"\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    };
    let (result, _) = tokio::join!(
        call(
            &state,
            "openDownload",
            json!({"url":format!("{url}a%20b?q=2")})
        ),
        server
    );
    assert_eq!(body(&state, &result.unwrap(), None).await, b"ok");
}

#[tokio::test]
async fn slow_source_feeds_direct_upload_before_the_next_fragment_arrives() {
    let (source, from) = listener().await;
    let (sink, to) = listener().await;
    let state = State::default();
    let (response, mut peer) =
        tokio::join!(call(&state, "openDownload", json!({"url":from})), async {
            let mut peer = accept(&source, "GET / HTTP/1.1", &[]).await;
            peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n")
                .await
                .unwrap();
            peer
        });
    let download = json!({"id":response.unwrap()["id"]});
    let id = call(&state, "openStream", json!({"url":to,"method":"PUT"}))
        .await
        .unwrap();
    let mut reader = read_headers(&sink, "PUT / HTTP/1.1").await;
    for byte in 0..20 {
        slow_fragment().await;
        peer.write_all(&[byte]).await.unwrap();
        let chunk = call(&state, "read", download.clone()).await.unwrap();
        assert_eq!(chunk, STANDARD.encode([byte]));
        assert!(
            call(&state, "writeStream", json!({"id":id,"chunk":chunk}))
                .await
                .unwrap()
                .is_null()
        );
        let mut frame = [0; 6];
        reader.read_exact(&mut frame).await.unwrap();
        assert_eq!(frame, [b'1', 13, 10, byte, 13, 10]);
    }
    assert!(call(&state, "read", download).await.unwrap().is_null());
    let (result, _) = tokio::join!(call(&state, "finishStream", json!({"id":id})), async {
        let mut end = [0; 5];
        reader.read_exact(&mut end).await.unwrap();
        assert_eq!(&end, b"0\r\n\r\n");
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    });
    assert!(body(&state, &result.unwrap(), None).await.is_empty());
}

#[tokio::test]
async fn dropped_pending_write_is_reported_once_at_shutdown() {
    let (socket, url) = listener().await;
    let state = State::default();
    let mut write = Box::pin(call(
        &state,
        "openDownload",
        json!({"url":url,"method":"POST"}),
    ));
    let _peer = tokio::select! {
        result=&mut write => panic!("unexpected response: {result:?}"),
        peer=read_headers(&socket,"POST / HTTP/1.1")=>peer,
    };
    drop(write);
    assert!(state.active.lock().unwrap().is_empty());
    assert!(state.stop());
    assert!(!state.stop());
}

#[tokio::test]
async fn abandoned_direct_upload_is_reported_once_at_shutdown() {
    let (socket, url) = listener().await;
    let state = State::default();
    call(&state, "openStream", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let _peer = read_headers(&socket, "PUT / HTTP/1.1").await;
    assert!(state.stop());
    assert!(!state.stop());
}

#[tokio::test]
async fn abort_does_not_finish_a_partial_direct_body() {
    let (socket, url) = listener().await;
    let state = State::default();
    let id = call(&state, "openStream", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let mut peer = read_headers(&socket, "PUT / HTTP/1.1").await;
    call(&state, "writeStream", json!({"id":id,"chunk":"YQ=="}))
        .await
        .unwrap();
    let mut frame = [0; 6];
    peer.read_exact(&mut frame).await.unwrap();
    assert_eq!(&frame, b"1\r\na\r\n");
    assert_eq!(
        call(&state, "abort", json!({"id":id})).await.unwrap_err(),
        "native.plugins.httpUncertain"
    );
    let mut tail = Vec::new();
    let closed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        peer.read_to_end(&mut tail),
    )
    .await
    .unwrap();
    if let Err(error) = closed {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    }
    assert!(tail.is_empty());
    assert_eq!(
        call(&state, "finishStream", json!({"id":id}))
            .await
            .unwrap_err(),
        INVALID
    );
}

#[tokio::test]
async fn source_activity_extends_only_a_pending_input_wait() {
    let (socket, url) = listener().await;
    let state = State::default();
    let id = call(&state, "openStream", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let mut peer = read_headers(&socket, "PUT / HTTP/1.1").await;
    let upstream = state.source.begin();
    for _ in 0..3 {
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(31)).await;
        tokio::task::yield_now().await;
        tokio::time::resume();
    }
    drop(upstream);
    assert!(
        call(&state, "writeStream", json!({"id":id,"chunk":"YQ=="}))
            .await
            .unwrap()
            .is_null()
    );
    let mut frame = [0; 6];
    peer.read_exact(&mut frame).await.unwrap();
    assert_eq!(&frame, b"1\r\na\r\n");
    let _unrelated = state.source.begin();
    let mut finish = Box::pin(call(&state, "finishStream", json!({"id":id})));
    let mut end = [0; 5];
    tokio::select! {
        result = &mut finish => panic!("unexpected response: {result:?}"),
        result = peer.read_exact(&mut end) => result.unwrap(),
    };
    assert_eq!(&end, b"0\r\n\r\n");
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(1), finish)
            .await
            .unwrap()
            .unwrap_err(),
        UNCERTAIN
    );
}

#[tokio::test]
async fn abort_after_stream_dispatch_only_marks_possible_writes_uncertain() {
    let (socket, url) = listener().await;
    for (method, expected) in [
        ("REPORT", Ok(Value::Null)),
        ("PROPFIND", Ok(Value::Null)),
        ("SEARCH", Ok(Value::Null)),
        ("Provider-Apply", Err(UNCERTAIN.to_owned())),
    ] {
        let state = State::default();
        let id = call(
            &state,
            "openStream",
            json!({"url":url,"method":method,"idleTimeoutMs":120_000}),
        )
        .await
        .unwrap();
        let _peer = read_headers(&socket, &format!("{method} / HTTP/1.1")).await;
        assert_eq!(call(&state, "abort", json!({"id":id})).await, expected);
        assert_eq!(
            call(&state, "finishStream", json!({"id":id}))
                .await
                .unwrap_err(),
            INVALID
        );
        assert!(!state.stop());
    }
}

#[tokio::test]
async fn custom_idle_deadline_applies_to_headers_and_each_body_read() {
    let (socket, url) = listener().await;
    let state = State::default();
    let (response, _peer) = tokio::join!(
        call(
            &state,
            "openDownload",
            json!({"url":url,"method":"REPORT","idleTimeoutMs":60_000})
        ),
        async {
            let mut peer = accept(&socket, "REPORT / HTTP/1.1", &[]).await;
            tokio::time::pause();
            tokio::time::advance(std::time::Duration::from_secs(31)).await;
            tokio::time::resume();
            peer.write_all(b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 1\r\n\r\n")
                .await
                .unwrap();
            peer
        }
    );
    let handle = json!({"id":response.unwrap()["id"]});
    let mut read = Box::pin(call(&state, "read", handle.clone()));
    tokio::time::pause();
    assert!(futures_util::poll!(&mut read).is_pending());
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    assert!(futures_util::poll!(&mut read).is_pending());
    tokio::time::advance(std::time::Duration::from_secs(30)).await;
    assert_eq!(read.await.unwrap_err(), FAILED);
    assert_eq!(call(&state, "read", handle).await.unwrap_err(), INVALID);
}

#[tokio::test]
async fn idle_direct_upload_fails_and_cannot_be_finished_again() {
    let (socket, url) = listener().await;
    let state = State::default();
    let id = call(&state, "openStream", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let _peer = read_headers(&socket, "PUT / HTTP/1.1").await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        call(&state, "finishStream", json!({"id":id}))
            .await
            .unwrap_err(),
        UNCERTAIN
    );
    assert_eq!(
        call(&state, "finishStream", json!({"id":id}))
            .await
            .unwrap_err(),
        INVALID
    );
}

#[tokio::test]
async fn large_uploads_reach_a_slow_reader_once_in_order() {
    for direct in [false, true] {
        let (socket, url) = listener().await;
        let state = State::default();
        let server = async {
            let (mut reader, headers) = capture_headers(&socket, "PUT / HTTP/1.1").await;
            if direct {
                assert!(
                    headers
                        .iter()
                        .any(|line| line == "transfer-encoding: chunked")
                );
            } else {
                assert!(headers.contains(&format!("content-length: {}", 33 * LIMIT)));
            }
            let mut received: usize = 0;
            let mut buffer = [0; 4096];
            let mut line = String::new();
            loop {
                let mut n = if direct {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                    usize::from_str_radix(line.trim(), 16).unwrap()
                } else {
                    33 * LIMIT - received
                };
                if n == 0 {
                    if direct {
                        reader.read_exact(&mut buffer[..2]).await.unwrap();
                        assert_eq!(&buffer[..2], b"\r\n");
                    }
                    break;
                }
                while n > 0 {
                    let count = n.min(buffer.len());
                    reader.read_exact(&mut buffer[..count]).await.unwrap();
                    assert!(
                        buffer[..count]
                            .iter()
                            .enumerate()
                            .all(|(i, byte)| usize::from(*byte) == (received + i) / LIMIT)
                    );
                    received += count;
                    n -= count;
                    if received.is_multiple_of(LIMIT) {
                        slow_fragment().await;
                    }
                }
                if direct {
                    reader.read_exact(&mut buffer[..2]).await.unwrap();
                    assert_eq!(&buffer[..2], b"\r\n");
                }
            }
            assert_eq!(received, 33 * LIMIT);
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        };
        let open = if direct { "openStream" } else { "openUpload" };
        let id = call(&state, open, json!({"url":url,"method":"PUT"}))
            .await
            .unwrap();
        let write_blocks = || async {
            for i in 0..33_u8 {
                let result = call(
                    &state,
                    if direct { "writeStream" } else { "write" },
                    json!({"id":id,"chunk":STANDARD.encode(vec![i;LIMIT])}),
                )
                .await
                .unwrap();
                assert_eq!(result, Value::Null);
            }
        };
        // A staged upload cannot connect until all 33 MiB have been spooled.
        if !direct {
            write_blocks().await;
        }
        let client = async {
            if direct {
                write_blocks().await;
            }
            let finish = if direct { "finishStream" } else { "finish" };
            assert_eq!(
                call(&state, finish, json!({"id":id})).await.unwrap()["status"],
                201
            );
            assert_eq!(
                call(&state, finish, json!({"id":id})).await.unwrap_err(),
                INVALID
            );
        };
        tokio::join!(server, client);
        assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
    }
}

#[tokio::test]
async fn direct_upload_handles_early_rejections_and_rejects_premature_success() {
    for code in [413, 503, 200] {
        let (socket, url) = listener().await;
        let state = State::default();
        let id = call(&state, "openStream", json!({"url":url,"method":"PUT"}))
            .await
            .unwrap();
        let mut reader = read_headers(&socket, "PUT / HTTP/1.1").await;
        reader
            .get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 {code} Early\r\nContent-Length: {}\r\n\r\n",
                    LIMIT + 1
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let result = loop {
            match call(
                &state,
                "writeStream",
                json!({"id":id,"chunk":STANDARD.encode(vec![1;65536])}),
            )
            .await
            {
                Ok(Value::Null) => continue,
                result => break result,
            }
        };
        if code == 200 {
            assert_eq!(result.unwrap_err(), UNCERTAIN);
        } else {
            let response = result.unwrap();
            assert_eq!(response["status"], code);
            let bytes = vec![42; LIMIT + 1];
            let (received, sent) = tokio::join!(
                body(&state, &response, None),
                reader.get_mut().write_all(&bytes)
            );
            sent.unwrap();
            assert!(received == bytes);
        }
        assert_eq!(
            call(&state, "finishStream", json!({"id":id}))
                .await
                .unwrap_err(),
            INVALID
        );
    }
}

#[tokio::test]
async fn abort_before_a_queued_read_prevents_it_from_waiting_for_data() {
    let (socket, url) = listener().await;
    let state = State::default();
    let (download, _peer) = tokio::join!(call(&state, "openDownload", json!({"url":url})), async {
        let mut peer = accept(&socket, "GET / HTTP/1.1", &[]).await;
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n")
            .await
            .unwrap();
        peer
    });
    let input = json!({"id":download.unwrap()["id"]});
    state.interrupt(&json!({"action":"abort","input":input}));
    assert_eq!(
        call(&state, "read", input.clone()).await.unwrap_err(),
        CANCELLED
    );
    call(&state, "abort", input).await.unwrap();
    assert!(state.active.lock().unwrap().is_empty());
}

#[tokio::test]
async fn abort_interrupts_a_pending_read_without_closing_other_handles() {
    let (socket, url) = listener().await;
    let state = State::default();
    let (download, _stream) =
        tokio::join!(call(&state, "openDownload", json!({"url":url})), async {
            let mut stream = accept(&socket, "GET / HTTP/1.1", &[]).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n")
                .await
                .unwrap();
            stream
        });
    let id = download.unwrap()["id"].clone();
    let upload = call(&state, "openUpload", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
    let mut read = Box::pin(call(&state, "read", json!({"id":id})));
    assert!(futures_util::poll!(&mut read).is_pending());
    state.interrupt(&json!({"action":"abort","input":{"id":id}}));
    assert_eq!(read.await.unwrap_err(), CANCELLED);
    call(&state, "abort", json!({"id":id})).await.unwrap();
    assert!(
        call(&state, "abort", json!({"id":id}))
            .await
            .unwrap()
            .is_null()
    );
    call(&state, "write", json!({"id":upload,"chunk":"AQ=="}))
        .await
        .unwrap();
    call(&state, "abort", json!({"id":upload})).await.unwrap();
    assert!(state.active.lock().unwrap().is_empty());
}

#[tokio::test]
async fn staged_dav_and_extension_bodies_preserve_method_case_and_length() {
    let (socket, url) = listener().await;
    let state = State::default();
    for method in [
        "REPORT",
        "PROPFIND",
        "SEARCH",
        "ACL",
        "BIND",
        "UNBIND",
        "MKREDIRECTREF",
        "VERSION-CONTROL",
        "X-Sync.v2",
    ] {
        let id = call(
            &state,
            "openUpload",
            json!({"url":url,"method":method,"headers":{"Depth":"1"},"idleTimeoutMs":90_000}),
        )
        .await
        .unwrap();
        call(
            &state,
            "write",
            json!({"id":id,"chunk":STANDARD.encode(b"<doc/>")}),
        )
        .await
        .unwrap();
        let (response, _) = tokio::join!(call(&state, "finish", json!({"id":id})), async {
            let (mut peer, headers) =
                capture_headers(&socket, &format!("{method} / HTTP/1.1")).await;
            assert!(headers.contains(&"depth: 1".to_string()));
            assert!(headers.contains(&"content-length: 6".to_string()));
            let mut bytes = [0; 6];
            peer.read_exact(&mut bytes).await.unwrap();
            assert_eq!(&bytes, b"<doc/>");
            peer.write_all(b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });
        let response = response.unwrap();
        assert_eq!(response["status"], 207);
        assert!(body(&state, &response, None).await.is_empty());
    }
}

#[tokio::test]
async fn direct_checks_never_open_a_socket_or_cross_into_live_calls() {
    let (socket, url) = listener().await;
    let state = State::default();
    let fixtures = Responses::from([(
        format!("HTTP X-Sync.v2 {url}"),
        HttpFixture {
            status: 409,
            body: json!({"bodyBase64":"AQ=="}).to_string(),
        },
    )]);
    let id = state
        .run(
            json!({"action":"openStream","input":{"url":url,"method":"X-Sync.v2"}}),
            Some(&fixtures),
            &Synthetic,
        )
        .await
        .unwrap();
    assert_eq!(
        call(&state, "writeStream", json!({"id":id,"chunk":"AQ=="}))
            .await
            .unwrap_err(),
        INVALID
    );
    state
        .run(
            json!({"action":"writeStream","input":{"id":id,"chunk":"AQ=="}}),
            Some(&fixtures),
            &Synthetic,
        )
        .await
        .unwrap();
    let response = state
        .run(
            json!({"action":"finishStream","input":{"id":id}}),
            Some(&fixtures),
            &Synthetic,
        )
        .await
        .unwrap();
    assert_eq!(response["status"], 409);
    assert_eq!(body(&state, &response, Some(&fixtures)).await, [1]);
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}
