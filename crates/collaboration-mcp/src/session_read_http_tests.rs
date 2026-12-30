//! The session read tools on the real `/mcp/session` listener (`mac-cutover/DEL-15`, R43, V10
//! cases 4 and 7, `pq-cryptography/V2` route half), over a real synced ticket authority feed,
//! real ML-DSA-65 tickets, real local owner proofs and a real session log.

use std::sync::Arc;

use collaboration_protocol::McpEndpoint;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use serde_json::{Value, json};
use switchboard_session_calls::{FollowRequest, FollowStart, PageRequest, ReadContractVersion};

use crate::LOCAL_OWNER_PROOF_HEADER;
use crate::read_ticket_fixture::{OTHER_PERSON, OWNER, ReadTicketFixture, workspace};

#[path = "session_read_http_rig.rs"]
mod rig;
use rig::{ReadRig, RefusalCase, structured, ticket};

#[tokio::test]
async fn the_session_endpoint_lists_the_read_tools_and_no_other_endpoint_does() {
    let rig = ReadRig::open().await;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let names = |answer: &Value| -> Vec<String> {
        answer["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect()
    };
    let (_, session) = rig.api.post_to(McpEndpoint::Session, &list).await;
    let (_, coordination) = rig.api.post_to(McpEndpoint::Coordination, &list).await;
    let listed = |name: &str| -> Value {
        session["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|tool| tool["name"] == name)
            .cloned()
            .expect("listed")
    };
    // Each tool takes exactly its contract request; its listed output schema accepts a real
    // reply the listener sends.
    let contract = |schema: schemars::Schema| serde_json::to_value(schema).expect("schema");
    assert_eq!(
        listed("session_read_page")["inputSchema"],
        contract(schemars::schema_for!(PageRequest))
    );
    assert_eq!(
        listed("session_read_follow")["inputSchema"],
        contract(schemars::schema_for!(FollowRequest))
    );
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let (_, _, body) = rig
        .call(
            "session_read_page",
            &rig.page_arguments(),
            &[ticket(&token)],
        )
        .await;
    let page = structured(&body);
    assert_eq!(page["kind"], "ok", "{body}");
    let validator = jsonschema::validator_for(&listed("session_read_page")["outputSchema"])
        .expect("output schema");
    assert!(validator.is_valid(&page), "{page}");
    for tool in [
        "session_read_inspect",
        "session_read_page",
        "session_read_follow",
        "session_read_search",
        "session_read_waiting_approvals",
    ] {
        assert!(names(&session).iter().any(|name| name == tool), "{tool}");
        assert!(
            !names(&coordination).iter().any(|name| name == tool),
            "{tool}"
        );
    }
}

/// `pq-cryptography/V2` (route half, loopback): the canonical signed 160-workspace ticket with
/// the normal MCP headers is admitted and its page answered.
#[tokio::test]
async fn a_160_workspace_ticket_reads_a_page_on_loopback() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 160);
    let (status, content_type, body) = rig
        .call(
            "session_read_page",
            &rig.page_arguments(),
            &[ticket(&token)],
        )
        .await;
    assert_eq!((status, content_type.as_str()), (200, "application/json"));
    assert_eq!(structured(&body)["kind"], "ok", "{body}");
}

/// `pq-cryptography/V2` (route half, Tailscale exposure): the same request arriving through
/// the Tailscale HTTPS exposure's authority is admitted too.
#[tokio::test]
async fn a_160_workspace_ticket_reads_a_page_through_the_tailscale_authority() {
    let proxy = crate::ProxyAuthority::new(
        "router.tailnet.ts.net".to_owned(),
        8443.try_into().expect("port"),
    )
    .expect("authority");
    let authority = proxy.authority();
    let rig = ReadRig::open_with(Some(proxy)).await;
    let token = ReadTicketFixture::ticket(OWNER, 160);
    let (status, _, body) = rig
        .call(
            "session_read_page",
            &rig.page_arguments(),
            &[ticket(&token), (HOST.as_str(), authority)],
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(structured(&body)["kind"], "ok", "{body}");
}

/// R43: a caller who may not read the session learns nothing. No credential, another person's
/// ticket, a nonexistent session, the old three-part address at the top and nested inside a
/// follow position, malformed arguments and a token one byte over
/// the cap are all the same status, content type and bytes for the same request id.
#[tokio::test]
async fn every_refused_read_is_the_same_bytes() {
    let rig = ReadRig::open().await;
    let owner = ReadTicketFixture::ticket(OWNER, 160);
    let other = ReadTicketFixture::ticket(OTHER_PERSON, 1);
    let over_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES + 1);
    let page = rig.page_arguments();
    let mut nonexistent = page.clone();
    nonexistent["address"]["sessionId"] = json!("no-such-session");
    let mut three_part = page.clone();
    three_part["address"]["endpointId"] = json!("claude-local");
    let mut malformed = page.clone();
    malformed["limit"] = json!("five");
    let cases: Vec<RefusalCase<'_>> = vec![
        ("no credential", page.clone(), vec![]),
        (
            "another person's ticket",
            page.clone(),
            vec![ticket(&other)],
        ),
        ("over the cap", page.clone(), vec![ticket(&over_cap)]),
        ("nonexistent", nonexistent, vec![ticket(&owner)]),
        ("three-part address", three_part, vec![ticket(&owner)]),
        ("malformed", malformed, vec![ticket(&owner)]),
    ];
    let mut answers = Vec::new();
    for (case, arguments, headers) in cases {
        let answer = rig.call("session_read_page", &arguments, &headers).await;
        assert_eq!(
            structured(&answer.2),
            json!({"kind": "ending", "ending": {"kind": "refused"}}),
            "{case}"
        );
        answers.push((case, answer));
    }
    for (case, answer) in &answers {
        assert_eq!(
            answer, &answers[0].1,
            "{case} differs from {}",
            answers[0].0
        );
    }

    let follow = |start: Value| {
        let mut arguments = serde_json::to_value(FollowRequest {
            address: rig.session.address().clone(),
            start: FollowStart::BaselineAsOf { as_of: None },
            max_bytes: (1_u32 << 20).try_into().expect("bytes"),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("follow request");
        arguments["start"] = start;
        arguments
    };
    let nested = follow(json!({
        "kind": "afterPosition",
        "position": {"kind": "savedHistory", "endpointId": "claude-local", "historyId": "x", "event": "1"},
    }));
    let (_, content_type, body) = rig
        .call("session_read_follow", &nested, &[ticket(&owner)])
        .await;
    assert_eq!(content_type, "text/event-stream");
    let end = body
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .map(structured)
        .expect("the end frame");
    assert_eq!(end["end"], json!({"kind": "refused"}), "{body}");
}

#[tokio::test]
async fn the_local_owner_alone_is_refused_on_a_workspace_session_and_reads_with_their_ticket() {
    let rig = ReadRig::open().await;
    let proof = rig.owner_proof();
    let alone = (AUTHORIZATION.as_str(), format!("LocalOwner {proof}"));
    let (_, _, body) = rig
        .call("session_read_page", &rig.page_arguments(), &[alone])
        .await;
    assert_eq!(
        structured(&body),
        json!({"kind": "ending", "ending": {"kind": "refused"}}),
        "{body}"
    );
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let (_, _, body) = rig
        .call(
            "session_read_page",
            &rig.page_arguments(),
            &[ticket(&token), (LOCAL_OWNER_PROOF_HEADER, proof)],
        )
        .await;
    assert_eq!(structured(&body)["kind"], "ok", "{body}");
}

/// A read credential reaches only the read and command tools: any other session tool refuses it
/// before it does anything.
#[tokio::test]
async fn a_ticket_on_another_session_tool_is_refused() {
    let rig = ReadRig::open().await;
    let other_tool = crate::endpoint_tool_names(McpEndpoint::Session)
        .into_iter()
        .find(|name| !name.starts_with("session_read_") && !name.starts_with("session_command_"))
        .expect("another session tool");
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let (_, _, body) = rig.call(&other_tool, &json!({}), &[ticket(&token)]).await;
    let message: Value = serde_json::from_str(
        body.lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap_or(&body),
    )
    .expect("JSON-RPC");
    assert_eq!(
        message["result"]["structuredContent"]["kind"], "readCredentialNotAccepted",
        "{other_tool}: {body}"
    );
}

/// The listener's DNS-rebinding guard and the transport checks stand in front of the read
/// tools, with the MCP library's answers.
#[tokio::test]
async fn read_calls_get_the_librarys_transport_answers() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let page = rig.page_arguments();
    let rebound = rig
        .call(
            "session_read_page",
            &page,
            &[
                ticket(&token),
                (HOST.as_str(), "rebound.example".to_owned()),
            ],
        )
        .await;
    assert_eq!(
        (rebound.0, rebound.2.as_str()),
        (403, "Forbidden: Host header is not allowed")
    );
    let not_acceptable = rig
        .call(
            "session_read_page",
            &page,
            &[
                ticket(&token),
                (ACCEPT.as_str(), "application/json".to_owned()),
            ],
        )
        .await;
    assert_eq!(
        (not_acceptable.0, not_acceptable.2.as_str()),
        (
            406,
            "Not Acceptable: Client must accept both application/json and text/event-stream"
        )
    );
    let not_json = rig
        .call(
            "session_read_page",
            &page,
            &[
                ticket(&token),
                (CONTENT_TYPE.as_str(), "text/plain".to_owned()),
            ],
        )
        .await;
    assert_eq!(
        (not_json.0, not_json.2.as_str()),
        (
            415,
            "Unsupported Media Type: Content-Type must be application/json"
        )
    );
    let unsupported = rig
        .call(
            "session_read_page",
            &page,
            &[
                ticket(&token),
                ("mcp-protocol-version", "1999-01-01".to_owned()),
            ],
        )
        .await;
    assert_eq!(
        (unsupported.0, unsupported.2.as_str()),
        (
            400,
            "Bad Request: Unsupported MCP-Protocol-Version: 1999-01-01"
        )
    );
}

/// A page prepared before an advance of its workspace's allowance is handed over as the one
/// refusal: the check happens at hand-over, not only at admission.
#[tokio::test]
async fn a_page_held_across_a_revocation_is_the_refusal() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let gate = Arc::clone(rig.feed.gate.gate());
    let arguments = rig.page_arguments();
    let headers = [ticket(&token)];
    let held = gate.release_hold().hold().await;
    let call = rig.call("session_read_page", &arguments, &headers);
    let mut call = std::pin::pin!(call);
    tokio::select! {
        biased;
        _answer = &mut call => panic!("the page passed a held barrier"),
        () = gate.release_hold().until_waiting(1) => {}
    }
    gate.advance_allowance_generation(&workspace(2).parse().expect("workspace"), 2);
    drop(held);
    let (_, _, body) = call.await;
    assert_eq!(
        structured(&body),
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
}

/// V10 (follow over SSE): frames are notifications, a newly saved reply arrives live, and an
/// advance of the session's workspace ends the follow with the refused end as its result.
#[tokio::test]
async fn a_follow_streams_frames_and_ends_refused_when_its_workspace_is_revoked() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let arguments = serde_json::to_value(FollowRequest {
        address: rig.session.address().clone(),
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow request");
    let response = rig
        .request("session_read_follow", &arguments, &[ticket(&token)])
        .send()
        .await
        .expect("POST");
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let mut response = response;
    let mut buffer = String::new();
    let mut next_event = async || -> Value {
        loop {
            if let Some(split) = buffer.find("\n\n") {
                let event: String = buffer.drain(..split + 2).collect();
                let data = event.trim().strip_prefix("data: ").expect("data line");
                return serde_json::from_str(data).expect("JSON-RPC");
            }
            let chunk = response.chunk().await.expect("bytes").expect("an event");
            buffer.push_str(std::str::from_utf8(&chunk).expect("UTF-8"));
        }
    };
    let baseline = next_event().await;
    assert_eq!(
        baseline["method"],
        super::mcp_server::FOLLOW_FRAME_NOTIFICATION_FOR_TESTS
    );
    assert_eq!(
        baseline["params"]["frame"]["kind"], "baseline",
        "{baseline}"
    );
    rig.session
        .save_reply("i2", 2, "a live reply")
        .await
        .expect("saved");
    let live = next_event().await;
    assert_eq!(live["params"]["frame"]["kind"], "event", "{live}");
    rig.feed
        .gate
        .gate()
        .advance_allowance_generation(&workspace(2).parse().expect("workspace"), 2);
    let end = next_event().await;
    assert_eq!(end["id"], 7);
    assert_eq!(
        end["result"]["structuredContent"]["end"],
        json!({"kind": "refused"}),
        "{end}"
    );
}

#[path = "session_read_load_http_tests.rs"]
mod load_cases;

#[path = "session_read_reader_http_tests.rs"]
mod reader_cases;

#[tokio::test]
async fn daemon_session_accepts_only_ticket_posts_and_reader_close_and_cuts_off_tcp_tickets() {
    use crate::{CollaborationApiListener, collaboration_api_router, serve_collaboration_api};
    use reqwest::header::CONNECTION;
    let rig = ReadRig::open().await;
    let directory = tempfile::Builder::new()
        .prefix("d")
        .rand_bytes(5)
        .tempdir_in("/tmp")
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
