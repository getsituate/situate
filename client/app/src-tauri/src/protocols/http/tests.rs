use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

async fn call(state: &State, action: &str, input: Value) -> Result<Value, String> {
    state
        .run(json!({"action":action,"input":input}), None)
        .await
}

async fn listener() -> (TcpListener, String) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    (socket, url)
}

async fn accept(socket: &TcpListener, first_line: &str, expected: &[u8]) -> tokio::net::TcpStream {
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
    }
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
    for (action, body, encoded) in [
        ("request", "é".as_bytes(), "é"),
        ("requestBytes", &[255, 0][..], "/wA="),
    ] {
        let state = State::default();
        let (result, _) = tokio::join!(
            call(
                &state,
                action,
                json!({"url":url,"method":"PROPFIND","headers":{"Depth":"1"},"body":encoded})
            ),
            serve(
                &socket,
                "PROPFIND / HTTP/1.1",
                body,
                "409 Conflict\r\nX-Test: first\r\nx-test: second",
                body
            )
        );
        let response = result.unwrap();
        assert_eq!(response["status"], 409);
        assert_eq!(response["headers"]["x-test"], json!(["first", "second"]));
        assert_eq!(response["body"], encoded);
    }
}

#[tokio::test]
async fn redirects_are_opt_in_same_origin_and_read_only() {
    let (socket, url) = listener().await;
    let (other, foreign) = listener().await;
    let state = State::default();
    let redirect = "307 Temporary Redirect\r\nLocation: /next";
    let (result, _) = tokio::join!(
        call(&state, "request", json!({"url":url,"method":"MOVE"})),
        serve(&socket, "MOVE / HTTP/1.1", &[], redirect, &[])
    );
    assert_eq!(result.unwrap()["status"], 307);
    let (result, _) = tokio::join!(
        call(&state, "request", json!({"url":url})),
        serve(&socket, "GET / HTTP/1.1", &[], redirect, &[])
    );
    assert_eq!(result.unwrap()["status"], 307);
    let input =
        json!({"url":url,"followSameOrigin":true,"headers":{"Authorization":"Bearer synthetic"}});
    let (result, _) = tokio::join!(call(&state, "request", input.clone()), async {
        serve(&socket, "GET / HTTP/1.1", &[], redirect, &[]).await;
        serve(&socket, "GET /next HTTP/1.1", &[], "200 OK", b"ok").await;
    });
    assert_eq!(result.unwrap()["body"], "ok");
    let blocked = format!("302 Found\r\nLocation: {foreign}");
    let (result, _) = tokio::join!(
        call(&state, "request", input),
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
    let id = call(
        &state,
        "openUpload",
        json!({"url":url,"method":"PUT","size":bytes.len()}),
    )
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
    assert_eq!(response["body"], "/w==");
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
async fn fragmented_32_mib_download_fits_in_33_reads_including_eof() {
    let (socket, url) = listener().await;
    let state = State::default();
    let server = async {
        let mut stream = accept(&socket, "GET / HTTP/1.1", &[]).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        for index in 0..32_u8 {
            let frame = [b"1000\r\n".as_slice(), &[index; 4096], b"\r\n"].concat();
            for _ in 0..256 {
                stream.write_all(&frame).await.unwrap();
            }
        }
        stream.write_all(b"0\r\n\r\n").await.unwrap();
    };
    let client = async {
        let mut admission = crate::ai_executor::InvocationState::default();
        admission.admit("open", false).unwrap();
        let result = call(&state, "openDownload", json!({"url":url}))
            .await
            .unwrap();
        let handle = json!({"id":result["id"]});
        for index in 0..32_u8 {
            admission.admit(&format!("read-{index}"), false).unwrap();
            let chunk = call(&state, "read", handle.clone()).await.unwrap();
            let bytes = STANDARD.decode(chunk.as_str().unwrap()).unwrap();
            assert_eq!(bytes.len(), 1 << 20);
            assert!(bytes.iter().all(|&byte| byte == index));
        }
        admission.admit("eof", false).unwrap();
        assert_eq!(call(&state, "read", handle).await.unwrap(), Value::Null);
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn truncated_download_fails_instead_of_returning_a_partial_final_chunk() {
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
        assert_eq!(
            call(&state, "read", handle.clone()).await.unwrap_err(),
            FAILED
        );
        assert_eq!(call(&state, "read", handle).await.unwrap_err(), INVALID);
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn aborted_incomplete_and_failed_writes_cannot_be_replayed() {
    let (socket, url) = listener().await;
    let state = State::default();
    for action in ["abort", "finish", "write"] {
        let id = call(
            &state,
            "openUpload",
            json!({"url":url,"method":"PUT","size":1}),
        )
        .await
        .unwrap();
        let mut input = json!({"id":id});
        if action == "write" {
            input["chunk"] = json!("AQI=");
        }
        assert_eq!(call(&state, action, input).await.is_ok(), action == "abort");
        assert!(call(&state, "finish", json!({"id":id})).await.is_err());
    }
    let id = call(
        &state,
        "openUpload",
        json!({"url":url,"method":"POST","size":1}),
    )
    .await
    .unwrap();
    call(&state, "write", json!({"id":id,"chunk":"AQ=="}))
        .await
        .unwrap();
    let (result, _) = tokio::join!(
        call(&state, "finish", json!({"id":id})),
        serve(&socket, "POST / HTTP/1.1", &[1], "", &[])
    );
    assert_eq!(result.unwrap_err(), FAILED);
    assert!(call(&state, "finish", json!({"id":id})).await.is_err());
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}

#[tokio::test]
async fn checks_use_only_synthetic_responses_and_bound_redirects() {
    let (socket, url) = listener().await;
    let state = State::default();
    let mut fixtures = Responses::new();
    let request = json!({"action":"request","input":{"url":url,"followSameOrigin":true}});
    assert_eq!(
        state
            .run(request.clone(), Some(&fixtures))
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
            .run(request.clone(), Some(&fixtures))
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
    assert_eq!(
        state.run(request, Some(&fixtures)).await.unwrap(),
        json!({"status":207,"headers":{"etag":["v2"]},"body":"ok"})
    );
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}

#[tokio::test]
async fn invalid_arguments_never_reach_the_transport() {
    let state = State::default();
    let url = "http://127.0.0.1/";
    for input in [
        json!({"url":"file:///path"}),
        json!({"url":"https://user:pass@example.invalid"}),
        json!({"url":url,"method":"CONNECT"}),
        json!({"url":url,"method":"TRACE"}),
        json!({"url":url,"method":"POST","followSameOrigin":true}),
        json!({"url":url,"headers":{"Host":"wrong"}}),
        json!({"url":url,"headers":{"Upgrade":"websocket"}}),
        json!({"url":url,"headers":{"X-HTTP-Method-Override":"CONNECT"}}),
        json!({"url":url,"headers":{"X-Test":"\r\n"}}),
        json!({"url":url,"extra":1}),
    ] {
        assert_eq!(call(&state, "request", input).await.unwrap_err(), INVALID);
    }
    assert_eq!(
        call(&state, "requestBytes", json!({"url":url,"body":"!"}))
            .await
            .unwrap_err(),
        INVALID
    );
    assert_eq!(
        call(
            &state,
            "openUpload",
            json!({"url":url,"method":"PUT","size":TRANSFER_LIMIT+1})
        )
        .await
        .unwrap_err(),
        TOO_LARGE
    );
    assert_eq!(
        call(
            &state,
            "request",
            json!({"url":url,"body":"x".repeat(LIMIT+1)})
        )
        .await
        .unwrap_err(),
        TOO_LARGE
    );
}

#[tokio::test]
async fn stop_discards_pending_transfer_and_blocks_reuse() {
    let state = State::default();
    let input = json!({"url":"http://127.0.0.1/","method":"PUT","size":1});
    let id = call(&state, "openUpload", input.clone()).await.unwrap();
    assert_eq!(
        call(&state, "openUpload", input).await.unwrap_err(),
        TOO_LARGE
    );
    state.stop();
    assert_eq!(
        call(&state, "finish", json!({"id":id})).await.unwrap_err(),
        CANCELLED
    );
    assert!(state.active.lock().unwrap().is_none());
}
