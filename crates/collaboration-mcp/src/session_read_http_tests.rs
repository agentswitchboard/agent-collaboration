//! The session read tools on the real `/mcp/session` listener (`mac-cutover/DEL-15`, R43, V10
//! cases 4 and 7, `pq-cryptography/V2` route half), over a real synced ticket authority feed,
//! real ML-DSA-65 tickets, real local owner proofs and a real session log.

use std::sync::Arc;

use collaboration_protocol::McpEndpoint;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use serde_json::{Value, json};
use switchboard_session_calls::{
    FollowRequest, FollowStart, PageRequest, PageSelector, ReadContractVersion,
};
use switchboard_session_read_service::test_support::OneSessionReader;
use switchboard_ticket_authority::LocalOwnerProofAuthority;

use crate::api_test_harness::{ServedApi, TEST_PROTOCOL_VERSION, api_config, test_identity};
use crate::read_ticket_fixture::{
    MACHINE, NOW_MS, OTHER_PERSON, OWNER, ReadTicketFixture, workspace,
};
use crate::{LOCAL_OWNER_PROOF_HEADER, SessionReadAdmission, SessionReadServing};

/// The saved records the Host would give a load: here, the reader's one session.
struct SavedSessionRecords(crate::SavedLoad);

impl crate::SavedSessionLoads for SavedSessionRecords {
    fn saved_load<'call>(
        &'call self,
        session_id: &'call workspace_ids::SessionId,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<crate::SavedLoad>> + Send + 'call>>
    {
        let found = (String::from(self.0.target.session_id.clone()) == session_id.as_str())
            .then(|| self.0.clone());
        Box::pin(async move { found })
    }
}

fn saved_record(session: &OneSessionReader) -> crate::SavedLoad {
    crate::SavedLoad {
        target: serde_json::from_value(json!({
            "endpoint": {"serviceId": "019abcde-f001-7a23-8b45-6789abcdef20", "endpointId": "claude-local"},
            "sessionId": session.address().session_id.as_str(),
        }))
        .expect("target"),
        working_directory: "/fixture/project".to_owned().try_into().expect("directory"),
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
    }
}

/// The session the reader holds is bound to workspace 2; the other person reads only workspace 1.
struct ReadRig {
    feed: ReadTicketFixture,
    proofs: LocalOwnerProofAuthority,
    session: OneSessionReader,
    api: ServedApi,
    http: reqwest::Client,
    _directory: tempfile::TempDir,
}

impl ReadRig {
    async fn open() -> Self {
        Self::open_with(None).await
    }

    async fn open_with(proxy: Option<crate::ProxyAuthority>) -> Self {
        let feed = ReadTicketFixture::synced(160);
        let directory = tempfile::tempdir().expect("tempdir");
        let session = OneSessionReader::open(
            directory.path(),
            MACHINE.parse().expect("machine"),
            &workspace(2).parse().expect("workspace"),
            Arc::clone(feed.gate.gate()),
            feed.clock.clone(),
        )
        .await
        .expect("session log");
        let proofs = LocalOwnerProofAuthority::new(501).expect("proof key");
        let mut config = api_config(test_identity().build(), directory.path());
        config.session_read = Some(SessionReadServing {
            admission: SessionReadAdmission::new(
                Arc::clone(&feed.gate),
                ReadTicketFixture::binding(),
                proofs.verifier(),
                MACHINE.parse().expect("machine"),
                feed.clock.clone(),
            ),
            reader: Arc::new(session.connect()),
            loads: Arc::new(SavedSessionRecords(saved_record(&session))),
            local_owner: collaboration_protocol::ProviderIdentity::try_human(
                "fixture-owner".to_owned(),
            )
            .expect("owner identity"),
        });
        let api = ServedApi::tcp_with_proxy_authority(&config, "127.0.0.1:0", None, proxy).await;
        Self {
            feed,
            proofs,
            session,
            api,
            http: reqwest::Client::new(),
            _directory: directory,
        }
    }

    fn owner_proof(&self) -> String {
        self.proofs
            .issuer()
            .issue(
                &MACHINE.parse().expect("machine"),
                &OWNER.parse().expect("owner"),
                NOW_MS,
            )
            .expect("proof")
    }

    fn page_arguments(&self) -> Value {
        serde_json::to_value(PageRequest {
            address: self.session.address().clone(),
            selector: PageSelector::Newest,
            limit: 5.try_into().expect("limit"),
            max_bytes: (1_u32 << 20).try_into().expect("bytes"),
            read_version: ReadContractVersion::FIRST,
        })
        .expect("page request")
    }

    fn request(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> reqwest::RequestBuilder {
        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        }))
        .expect("body");
        let mut request = self
            .http
            .post(self.api.url(McpEndpoint::Session))
            .body(body);
        // The normal MCP headers, each replaced by the case's own value when it names one.
        for (name, value) in [
            (CONTENT_TYPE.as_str(), "application/json"),
            (ACCEPT.as_str(), "application/json, text/event-stream"),
            ("mcp-protocol-version", TEST_PROTOCOL_VERSION),
        ] {
            if !headers
                .iter()
                .any(|(given, _)| given.eq_ignore_ascii_case(name))
            {
                request = request.header(name, value);
            }
        }
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        request
    }

    /// Status, content type and body of one read tool call.
    async fn call(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> (u16, String, String) {
        let response = self
            .request(tool, arguments, headers)
            .send()
            .await
            .expect("POST");
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        (status, content_type, response.text().await.expect("body"))
    }
}

/// One refused read: what it is, its arguments and its headers.
type RefusalCase<'header> = (&'static str, Value, Vec<(&'header str, String)>);

fn ticket(token: &str) -> (&'static str, String) {
    (AUTHORIZATION.as_str(), format!("SwitchboardTicket {token}"))
}

fn structured(body: &str) -> Value {
    let message: Value = serde_json::from_str(body).expect("JSON-RPC");
    message["result"]["structuredContent"].clone()
}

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
/// follow position, malformed arguments, an unserved read version and a token one byte over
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
    let mut unserved = page.clone();
    unserved["readVersion"] = json!(99);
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
        ("unserved version", unserved, vec![ticket(&owner)]),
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
            read_version: ReadContractVersion::FIRST,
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
    assert_eq!(structured(&body)["kind"], "ending", "{body}");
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

/// A read credential reaches only the read tools: any other session tool refuses it before it
/// does anything.
#[tokio::test]
async fn a_ticket_on_another_session_tool_is_refused() {
    let rig = ReadRig::open().await;
    let other_tool = crate::endpoint_tool_names(McpEndpoint::Session)
        .into_iter()
        .find(|name| !name.starts_with("session_read_"))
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
        read_version: ReadContractVersion::FIRST,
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

fn load_arguments(rig: &ReadRig) -> Value {
    serde_json::to_value(switchboard_session_payloads::LoadRequest {
        address: rig.session.address().clone(),
        operation_id: "019abcde-f001-7a23-8b45-6789abcdef99"
            .parse()
            .expect("operation id"),
    })
    .expect("load request")
}

/// G6, G8: a ticket alone never loads, the local owner alone never loads a workspace session,
/// and the owner with their own ticket is admitted. This listener's application has no
/// provider backend, so the admitted load cannot start and ends as an authorized
/// unavailable, addressed to the session (G8: a failed load is `StoreUnavailable`).
#[tokio::test]
async fn only_the_local_owner_with_their_ticket_loads_a_workspace_session() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let proof = rig.owner_proof();
    let arguments = load_arguments(&rig);
    let refused = json!({"kind": "ending", "ending": {"kind": "refused"}});
    let (_, _, ticket_alone) = rig
        .call("session_read_load", &arguments, &[ticket(&token)])
        .await;
    assert_eq!(structured(&ticket_alone), refused, "{ticket_alone}");
    let (_, _, owner_alone) = rig
        .call(
            "session_read_load",
            &arguments,
            &[(AUTHORIZATION.as_str(), format!("LocalOwner {proof}"))],
        )
        .await;
    assert_eq!(structured(&owner_alone), refused, "{owner_alone}");
    let (_, _, admitted) = rig
        .call(
            "session_read_load",
            &arguments,
            &[ticket(&token), (LOCAL_OWNER_PROOF_HEADER, proof)],
        )
        .await;
    let reply = structured(&admitted);
    assert_eq!(reply["ending"]["kind"], "authorized", "{admitted}");
    assert_eq!(
        reply["ending"]["ending"]["kind"], "unavailable",
        "{admitted}"
    );
    assert_eq!(
        reply["ending"]["ending"]["reason"], "storeUnavailable",
        "{admitted}"
    );
}

/// A load query reads back only a load of this session: an operation the Router never ran is
/// the one refusal, the same bytes as a caller who may not read the session at all.
#[tokio::test]
async fn a_load_query_for_an_unknown_operation_is_the_one_refusal() {
    let rig = ReadRig::open().await;
    let mut query = load_arguments(&rig);
    query["operationId"] = json!("019abcde-f001-7a23-8b45-6789abcdef98");
    let owner = ReadTicketFixture::ticket(OWNER, 2);
    let other = ReadTicketFixture::ticket(OTHER_PERSON, 1);
    let known_reader = rig
        .call("session_read_load_query", &query, &[ticket(&owner)])
        .await;
    let outsider = rig
        .call("session_read_load_query", &query, &[ticket(&other)])
        .await;
    assert_eq!(
        structured(&known_reader.2),
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
    assert_eq!(known_reader, outsider);
}
