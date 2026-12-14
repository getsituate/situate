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

async fn read_headers(socket: &TcpListener, first_line: &str) -> BufReader<tokio::net::TcpStream> {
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
    stream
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
        for index in 0..33_u8 {
            let chunk = call(&state, "read", handle.clone()).await.unwrap();
            let bytes = STANDARD.decode(chunk.as_str().unwrap()).unwrap();
            assert_eq!(bytes.len(), 1 << 20);
            assert!(bytes.iter().all(|&byte| byte == index));
        }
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
            json!({"url":url,"method":"PUT","size":1_u64 << 53})
        )
        .await
        .unwrap_err(),
        INVALID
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
        call(&state, "request", json!({"url":format!("{url}a%20b?q=2")})),
        server
    );
    assert_eq!(result.unwrap()["body"], "ok");
}

#[tokio::test]
async fn abandoned_direct_upload_is_reported_once_at_shutdown() {
    let (_socket, url) = listener().await;
    let state = State::default();
    call(&state, "openStream", json!({"url":url,"method":"PUT"}))
        .await
        .unwrap();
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
        FAILED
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
            let mut reader = read_headers(&socket, "PUT / HTTP/1.1").await;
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
        let client = async {
            let id = if direct {
                call(&state, "openStream", json!({"url":url,"method":"PUT"}))
                    .await
                    .unwrap()
            } else {
                call(
                    &state,
                    "openUpload",
                    json!({"url":url,"method":"PUT","size":33*LIMIT}),
                )
                .await
                .unwrap()
            };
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
            .write_all(format!("HTTP/1.1 {code} Early\r\nContent-Length: 2\r\n\r\nno").as_bytes())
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
            assert_eq!(result.unwrap_err(), FAILED);
        } else {
            let response = result.unwrap();
            assert_eq!(response["status"], code);
            assert_eq!(response["body"], "bm8=");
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
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nx")
                .await
                .unwrap();
            stream
        });
    let id = download.unwrap()["id"].clone();
    let upload = call(
        &state,
        "openUpload",
        json!({"url":url,"method":"PUT","size":1}),
    )
    .await
    .unwrap();
    let mut read = Box::pin(call(&state, "read", json!({"id":id})));
    assert!(futures_util::poll!(&mut read).is_pending());
    state.interrupt(&json!({"action":"abort","input":{"id":id}}));
    assert_eq!(read.await.unwrap_err(), CANCELLED);
    call(&state, "abort", json!({"id":id})).await.unwrap();
    assert!(call(&state, "abort", json!({"id":id})).await.is_err());
    call(&state, "write", json!({"id":upload,"chunk":"AQ=="}))
        .await
        .unwrap();
    call(&state, "abort", json!({"id":upload})).await.unwrap();
    assert!(state.active.lock().unwrap().is_empty());
}

#[tokio::test]
async fn direct_checks_never_open_a_socket_or_cross_into_live_calls() {
    let (socket, url) = listener().await;
    let state = State::default();
    let fixtures = Responses::from([(
        format!("HTTP PUT {url}"),
        HttpFixture {
            status: 409,
            body: json!({"bodyBase64":"AQ=="}).to_string(),
        },
    )]);
    let id = state
        .run(
            json!({"action":"openStream","input":{"url":url,"method":"PUT"}}),
            Some(&fixtures),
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
        )
        .await
        .unwrap();
    let response = state
        .run(
            json!({"action":"finishStream","input":{"id":id}}),
            Some(&fixtures),
        )
        .await
        .unwrap();
    assert_eq!(response["status"], 409);
    assert_eq!(response["body"], "AQ==");
    assert!(futures_util::poll!(Box::pin(socket.accept())).is_pending());
}
