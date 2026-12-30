use super::*;
#[tokio::test]
async fn daemon_session_accepts_only_ticket_posts_and_reader_close_and_cuts_off_tcp_tickets() {
    use crate::{CollaborationApiListener, collaboration_api_router, serve_collaboration_api};
    use reqwest::header::CONNECTION;
    let rig = ReadRig::open().await;
    let directory = tempfile::Builder::new()
        .prefix("d")
        .rand_bytes(5)
        .tempdir()
        .unwrap();
    let path = directory.path().join("mcp.sock");
    let unix = tokio::net::UnixListener::bind(&path).unwrap();
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = tcp.local_addr().unwrap();
    let daemon =
        collaboration_api_router(&rig.config, CollaborationApiListener::DaemonMcpUnixSocket);
    let local = collaboration_api_router(
        &rig.config,
        CollaborationApiListener::LoopbackTcp {
            address,
            allow_switchboard_ticket: false,
        },
    );
    let stop = rig.config.shutdown.clone();
    let unix_task = tokio::spawn(serve_collaboration_api(unix, daemon, stop.clone()));
    let tcp_task = tokio::spawn(serve_collaboration_api(tcp, local, stop.clone()));
    let http = reqwest::Client::builder()
        .unix_socket(path)
        .build()
        .unwrap();
    let url = "http://localhost/mcp/session";
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let auth = ticket(&token).1;
    let check_response = |response: &reqwest::Response, status: u16| {
        assert_eq!(response.status(), status);
        assert_eq!(response.headers().get(CONNECTION).unwrap(), "close");
    };
    for route in ["workspace", "coordination", "other"] {
        let response = http
            .post(format!("http://localhost/mcp/{route}"))
            .send()
            .await
            .unwrap();
        check_response(&response, 404);
    }
    for method in [
        reqwest::Method::GET,
        reqwest::Method::PUT,
        reqwest::Method::PATCH,
    ] {
        check_response(&http.request(method, url).send().await.unwrap(), 405);
    }
    for request in [
        http.post(url),
        http.post(url).bearer_auth("wrong"),
        http.post(url).header(AUTHORIZATION, "LocalOwner proof"),
        http.post(url)
            .header(AUTHORIZATION, &auth)
            .header(LOCAL_OWNER_PROOF_HEADER, rig.owner_proof()),
    ] {
        check_response(&request.send().await.unwrap(), 401);
    }
    let origin = http
        .post(url)
        .header(AUTHORIZATION, &auth)
        .header("origin", "http://localhost")
        .send()
        .await
        .unwrap();
    check_response(&origin, 403);
    let post = |tool: &str, args: &Value| {
        let mut request = rig
            .request(
                tool,
                args,
                &[ticket(&token), ("mcp-session-id", "reader-one".into())],
            )
            .build()
            .unwrap();
        *request.url_mut() = url.parse().unwrap();
        http.execute(request)
    };
    let page = post("session_read_page", &rig.page_arguments())
        .await
        .unwrap();
    check_response(&page, 200);
    assert_eq!(structured(&page.text().await.unwrap())["kind"], "ok");
    let args = serde_json::to_value(FollowRequest {
        side_lease_id: None,
        address: rig.session.address().clone(),
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().unwrap(),
        read_version: ReadContractVersion::SERVED,
    })
    .unwrap();
    let mut follow = post("session_read_follow", &args).await.unwrap();
    check_response(&follow, 200);
    assert_eq!(
        follow.headers().get(CONTENT_TYPE).unwrap(),
        "text/event-stream"
    );
    assert!(follow.chunk().await.unwrap().is_some());
    drop(follow);
    let closed = http
        .delete(url)
        .header(AUTHORIZATION, &auth)
        .header("mcp-session-id", "reader-one")
        .send()
        .await
        .unwrap();
    check_response(&closed, 204);
    let local_url = format!("http://{address}/mcp/session");
    assert_eq!(
        rig.http
            .post(&local_url)
            .header(AUTHORIZATION, &auth)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        rig.http
            .delete(&local_url)
            .header(AUTHORIZATION, format!("LocalOwner {}", rig.owner_proof()))
            .header("mcp-session-id", "reader-one")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    stop.cancel();
    unix_task.await.unwrap().unwrap();
    tcp_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn proxied_listener_rejects_forged_expired_and_empty_tickets_on_every_endpoint_and_method() {
    let proxy = crate::ProxyAuthority::new(
        "router.tailnet.ts.net".to_owned(),
        std::num::NonZeroU16::new(8443).unwrap(),
    )
    .unwrap();
    let rig = ReadRig::open_with(Some(proxy)).await;
    let valid_ticket = ReadTicketFixture::ticket(OWNER, 2);
    let invalid_headers = [
        ("forged", "SwitchboardTicket forged-garbage".to_owned()),
        ("empty", "SwitchboardTicket ".to_owned()),
    ];
    let requests = [
        (
            "initialize",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": crate::api_test_harness::TEST_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "probe", "version": "1.0" },
                },
            }),
        ),
        (
            "tools/list",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {},
            }),
        ),
        (
            "tools/call",
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "session_read_page", "arguments": rig.page_arguments() },
            }),
        ),
    ];

    for endpoint in McpEndpoint::ALL {
        for (ticket_kind, auth_value) in &invalid_headers {
            for (method_name, payload) in &requests {
                let response = rig
                    .http
                    .post(rig.api.url(endpoint))
                    .header(ACCEPT, "application/json, text/event-stream")
                    .header(CONTENT_TYPE, "application/json")
                    .header(
                        "mcp-protocol-version",
                        crate::api_test_harness::TEST_PROTOCOL_VERSION,
                    )
                    .header(AUTHORIZATION, auth_value)
                    .body(serde_json::to_vec(payload).unwrap())
                    .send()
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    401,
                    "proxied {endpoint:?} {method_name} with {ticket_kind} ticket must return 401"
                );
            }
        }
    }

    // Valid ticket still works as before.
    let (status, _, body) = rig
        .call(
            "session_read_page",
            &rig.page_arguments(),
            &[ticket(&valid_ticket)],
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(structured(&body)["kind"], "ok");

    // Advance clock past ticket expiry + CLOCK_SKEW_MS: the same ticket must now return 401
    // for initialize, tools/list, and tools/call across all three endpoints.
    rig.feed
        .clock
        .advance(std::time::Duration::from_secs(360))
        .unwrap();
    let expired_auth = format!("SwitchboardTicket {valid_ticket}");
    for endpoint in McpEndpoint::ALL {
        for (method_name, payload) in &requests {
            let response = rig
                .http
                .post(rig.api.url(endpoint))
                .header(ACCEPT, "application/json, text/event-stream")
                .header(CONTENT_TYPE, "application/json")
                .header(
                    "mcp-protocol-version",
                    crate::api_test_harness::TEST_PROTOCOL_VERSION,
                )
                .header(AUTHORIZATION, &expired_auth)
                .body(serde_json::to_vec(payload).unwrap())
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                401,
                "proxied {endpoint:?} {method_name} with expired ticket must return 401"
            );
        }
    }

    // Host's own readiness check still passes on /mcp/session.
    let proof = rig
        .api
        .readiness_proof()
        .expect("proxied listener carries readiness proof")
        .header_value();
    let readiness_tools = rig
        .http
        .post(rig.api.url(McpEndpoint::Session))
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .header(
            "mcp-protocol-version",
            crate::api_test_harness::TEST_PROTOCOL_VERSION,
        )
        .header(crate::READINESS_PROOF_HEADER, proof)
        .body(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/list",
                "params": {},
            }))
            .unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(readiness_tools.status(), 200);

    let readiness_endpoints = rig
        .http
        .post(rig.api.url(McpEndpoint::Session))
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .header(
            "mcp-protocol-version",
            crate::api_test_harness::TEST_PROTOCOL_VERSION,
        )
        .header(crate::READINESS_PROOF_HEADER, proof)
        .body(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "endpoints_list", "arguments": {} },
            }))
            .unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(readiness_endpoints.status(), 200);

    rig.api.stop().await;
}
