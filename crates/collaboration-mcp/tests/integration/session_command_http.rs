//! The session command tools' catalog and caller admission on the real `/mcp/session` listener
//! (`mac-cutover/DEL-16`), and the local owner driving a session bound to no workspace through
//! all seven tools.

use collaboration_protocol::{
    EndpointId, EndpointRef, McpEndpoint, OperationId, SessionId, SessionRef, UuidIdentity,
};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, CancelStageRequest,
    CommandRequest, FinalizeStageRequest, ReadContractVersion, RequestStatusRequest,
};
use workspace_capability_ticket::WorkspacePermissions;

use crate::command_requests::{
    COMMAND_TOOLS, STAGED_TEXT, append_piece, begin_stage, body_range, cancel_stage,
    every_tool_call, finalize_stage, local_owner, refusal_of, rename, status, ticket,
    unavailable_of, unknown_blob,
};
use crate::read_ticket_fixture::{OWNER, ReadTicketFixture};
use crate::session_command_rig::CommandRig;

/// An agent session's `Bearer` token, bound to a session the Router holds.
fn agent_bearer(registry: &SessionMcpTokenRegistry) -> (&'static str, String) {
    let endpoint = EndpointRef {
        service_id: UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())
            .expect("service uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
    };
    let pending = registry
        .mint_pending(endpoint.clone(), OperationId::generate(), None)
        .expect("mint pending");
    let session = SessionRef {
        endpoint,
        session_id: SessionId::try_from("agent-session".to_owned()).expect("session id"),
    };
    let token = pending.bearer_token().to_owned();
    assert!(registry.bind_pending(&pending.handle(), session));
    (AUTHORIZATION.as_str(), format!("Bearer {token}"))
}

#[tokio::test]
async fn the_session_endpoint_lists_the_command_tools_and_no_other_endpoint_does() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let session = rig.listed_tools(McpEndpoint::Session).await;
    let coordination = rig.listed_tools(McpEndpoint::Coordination).await;
    let workspace = rig.listed_tools(McpEndpoint::Workspace).await;
    let listed =
        |tools: &[Value], name: &str| tools.iter().find(|tool| tool["name"] == name).cloned();
    let contract = |schema: schemars::Schema| serde_json::to_value(schema).expect("schema");
    let inputs = [
        contract(schemars::schema_for!(CommandRequest)),
        contract(schemars::schema_for!(BeginStageRequest)),
        contract(schemars::schema_for!(AppendStagePieceRequest)),
        contract(schemars::schema_for!(FinalizeStageRequest)),
        contract(schemars::schema_for!(CancelStageRequest)),
        contract(schemars::schema_for!(RequestStatusRequest)),
        contract(schemars::schema_for!(BodyRangeRequest)),
    ];
    for (tool, input) in COMMAND_TOOLS.into_iter().zip(inputs) {
        let definition = listed(&session, tool).unwrap_or_else(|| panic!("{tool} not listed"));
        assert_eq!(definition["inputSchema"], input, "{tool}");
        assert_eq!(definition["outputSchema"]["type"], "object", "{tool}");
        jsonschema::validator_for(&definition["outputSchema"])
            .unwrap_or_else(|error| panic!("{tool} output schema: {error}"));
        assert!(listed(&coordination, tool).is_none(), "{tool}");
        assert!(listed(&workspace, tool).is_none(), "{tool}");
    }
}

/// No credential, an agent's verified `Bearer` session and a refused ticket are each answered
/// every command tool's one refusal, and the command owner never acts for them.
#[tokio::test]
async fn an_agent_session_no_credential_or_a_refused_ticket_is_refused_by_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let over_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES + 1);
    let callers = [
        ("no credential", vec![]),
        ("agent session", vec![agent_bearer(&rig.agent_tokens)]),
        ("refused ticket", vec![ticket(&over_cap)]),
    ];
    for (caller, headers) in callers {
        for (tool, arguments) in every_tool_call(&rig) {
            let (status, content_type, reply) = rig.call(tool, &arguments, &headers).await;
            assert_eq!(
                (status, content_type.as_str()),
                (200, "application/json"),
                "{caller} {tool}"
            );
            assert_eq!(reply, refusal_of(tool), "{caller} {tool}");
        }
    }
    assert_eq!(rig.central.published(), Vec::<String>::new());
}

#[tokio::test]
async fn a_ticket_the_authority_cannot_check_now_is_unavailable_on_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::unsynced(), Some(1)).await;
    let token = ReadTicketFixture::ticket(OWNER, 1);
    for (tool, arguments) in every_tool_call(&rig) {
        let (_, _, reply) = rig.call(tool, &arguments, &[ticket(&token)]).await;
        assert_eq!(reply, unavailable_of(tool), "{tool}");
    }
    assert_eq!(rig.central.published(), Vec::<String>::new());
}

/// A workspace ticket whose grant is read only reads the session and never drives it: the
/// command owner refuses its command and answers its body range read.
#[tokio::test]
async fn a_read_only_ticket_is_refused_a_command_and_reads_a_body_range() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), Some(2)).await;
    let token = ReadTicketFixture::ticket_granting(OWNER, 2, WorkspacePermissions::Read);
    let rename = rename(&rig, 0x5101, "not yours to rename");
    let (_, _, reply) = rig
        .call("session_command_submit", &rename, &[ticket(&token)])
        .await;
    assert_eq!(reply, json!({"kind": "refused"}));
    assert_eq!(rig.central.published(), Vec::<String>::new());
    let range = body_range(&rig, &unknown_blob());
    let (_, _, reply) = rig
        .call("session_command_body_range", &range, &[ticket(&token)])
        .await;
    assert_eq!(reply["kind"], "ok", "{reply}");
    assert_eq!(reply["body"], json!({"kind": "notFound"}), "{reply}");
}

/// The local owner drives a session bound to no workspace through every command tool, end to
/// end through the Router's command owner and its session log.
#[tokio::test]
async fn the_local_owner_drives_an_unbound_session_through_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    exercise_commands(&rig, ReadContractVersion::SERVED).await;
}

async fn exercise_commands(rig: &CommandRig, version: ReadContractVersion) {
    let owner = [local_owner(rig)];
    let call = async |tool: &str, mut arguments: Value| -> Value {
        assert_eq!(arguments["readVersion"], 2);
        arguments["readVersion"] = json!(version);
        let (status, content_type, reply) = rig.call(tool, &arguments, &owner).await;
        assert_eq!(
            (status, content_type.as_str()),
            (200, "application/json"),
            "{tool}: {reply}"
        );
        reply
    };

    let renamed = call(
        "session_command_submit",
        rename(rig, 0x5201, "dunlin notes"),
    )
    .await;
    assert_eq!(renamed["kind"], "answered", "{renamed}");
    assert_eq!(renamed["ending"]["kind"], "renamed", "{renamed}");
    assert_eq!(renamed["ending"]["title"], "dunlin notes", "{renamed}");
    assert_eq!(rig.central.published(), vec!["dunlin notes".to_owned()]);
    let tools = rig.listed_tools(McpEndpoint::Session).await;
    let submit_output = tools
        .iter()
        .find(|tool| tool["name"] == "session_command_submit")
        .map(|tool| tool["outputSchema"].clone())
        .expect("submit listed");
    let validator = jsonschema::validator_for(&submit_output).expect("output schema");
    assert!(validator.is_valid(&renamed), "{renamed}");

    let asked = call("session_command_status", status(rig, 0x5201)).await;
    assert_eq!(asked["kind"], "answered", "{asked}");
    assert_eq!(asked["outcome"]["kind"], "onRecord", "{asked}");
    assert_eq!(asked["outcome"]["standing"], "ended", "{asked}");

    let staging = call("session_command_stage_begin", begin_stage(rig, 0x5202)).await;
    assert_eq!(staging["kind"], "staging", "{staging}");
    assert_eq!(staging["receivedBytes"], 0, "{staging}");
    let stage_id = staging["stageId"].as_str().expect("stage id").to_owned();
    let appended = call("session_command_stage_append", append_piece(rig, &stage_id)).await;
    assert_eq!(appended["kind"], "staging", "{appended}");
    assert_eq!(appended["receivedBytes"], STAGED_TEXT.len(), "{appended}");
    let finalized = call(
        "session_command_stage_finalize",
        finalize_stage(rig, &stage_id),
    )
    .await;
    assert_eq!(finalized["kind"], "answered", "{finalized}");
    assert_eq!(finalized["ending"]["kind"], "queued", "{finalized}");
    let queued = call("session_command_status", status(rig, 0x5202)).await;
    assert_eq!(queued["outcome"]["standing"], "queued", "{queued}");

    let abandoned = call("session_command_stage_begin", begin_stage(rig, 0x5203)).await;
    let abandoned_id = abandoned["stageId"].as_str().expect("stage id").to_owned();
    let cancelled = call(
        "session_command_stage_cancel",
        cancel_stage(rig, &abandoned_id),
    )
    .await;
    assert_eq!(cancelled["kind"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["stageId"], abandoned_id.as_str(), "{cancelled}");

    let range = call(
        "session_command_body_range",
        body_range(rig, &unknown_blob()),
    )
    .await;
    assert_eq!(range["kind"], "ok", "{range}");
}

// Load and load_query carry no readVersion. These five reads and all seven
// command tools pass through the version check on the same listener.
fn versioned_reads(rig: &CommandRig) -> [(&'static str, Value); 5] {
    let address = rig.session.address();
    [
        ("session_read_inspect", json!({"address":address})),
        (
            "session_read_page",
            json!({"address":address,"selector":{"kind":"newest"},"limit":5,"maxBytes":524288}),
        ),
        (
            "session_read_waiting_approvals",
            json!({"address":address,"pinId":crate::read_ticket_fixture::v7(0x5501)}),
        ),
        (
            "session_read_search",
            json!({"machineId":address.machine_id,"selector":{"kind":"words","words":"dunlin"},"limit":5}),
        ),
        (
            "session_read_follow",
            json!({"address":address,"start":{"kind":"baselineAsOf"},"maxBytes":1048576}),
        ),
    ]
}

async fn assert_rejected_before_lookup(rig: &CommandRig) {
    let owner = [local_owner(rig)];
    let before = rig.session.directory_lookups();
    let mut calls = every_tool_call(rig);
    calls.extend(versioned_reads(rig));
    for (tool, mut body) in calls {
        for version in [
            json!(0),
            json!(3),
            json!(99),
            json!("1"),
            json!(4294967296_u64),
        ] {
            body["readVersion"] = version;
            let mut missing = body.clone();
            if tool == "session_read_search" {
                missing["machineId"] = json!(crate::read_ticket_fixture::v7(0x5502));
            } else {
                missing["address"]["sessionId"] = json!("missing");
            }
            for args in [&body, &missing] {
                let response = rig
                    .tool_request(tool, args, &owner)
                    .send()
                    .await
                    .expect("POST");
                assert_eq!(
                    response.headers()[reqwest::header::CONTENT_TYPE],
                    "application/json",
                    "{tool}"
                );
                let wire: Value = response.json().await.expect("RPC");
                assert_eq!(
                    wire,
                    json!({"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"send readVersion 2"}}),
                    "{tool} version {}",
                    body["readVersion"]
                );
                assert_eq!(rig.session.directory_lookups(), before, "{tool}");
            }
        }
    }
    assert!(rig.central.published().is_empty());
}

async fn exercise_reads(rig: &CommandRig, version: ReadContractVersion) {
    let owner = [local_owner(rig)];
    let mut pin = Value::Null;
    for (tool, mut body) in versioned_reads(rig) {
        body["readVersion"] = json!(version);
        if tool == "session_read_waiting_approvals" {
            body["pinId"] = pin.clone();
        }
        if tool == "session_read_follow" {
            let mut response = rig
                .tool_request(tool, &body, &owner)
                .send()
                .await
                .expect("follow");
            assert_eq!(
                response.headers()[reqwest::header::CONTENT_TYPE],
                "text/event-stream"
            );
            let mut bytes = Vec::new();
            while !bytes.windows(2).any(|pair| pair == b"\n\n") {
                bytes.extend_from_slice(&response.chunk().await.expect("stream").expect("frame"));
            }
            let data = std::str::from_utf8(&bytes)
                .expect("UTF-8")
                .split_once("\n\n")
                .expect("SSE event")
                .0
                .strip_prefix("data: ")
                .expect("data");
            let notification: Value = serde_json::from_str(data).expect("notification");
            assert_eq!(notification["params"]["frame"]["kind"], "baseline");
            continue;
        }
        let (_, _, answer) = rig.call(tool, &body, &owner).await;
        assert_eq!(answer["kind"], "ok", "{tool} {version:?}: {answer}");
        if tool == "session_read_page" {
            pin = answer["body"]["pinId"].clone();
            assert!(pin.is_string());
        }
    }
}

#[tokio::test]
async fn session_tools_require_the_served_read_version_before_lookup() {
    assert_eq!(ReadContractVersion::V1.get(), 1);
    assert_eq!(ReadContractVersion::V2.get(), 2);
    assert_eq!(ReadContractVersion::SERVED, ReadContractVersion::V2);
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    assert_rejected_before_lookup(&rig).await;
    drop(rig);
    for version in [ReadContractVersion::V1, ReadContractVersion::V2] {
        let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
        let before = rig.session.directory_lookups();
        exercise_reads(&rig, version).await;
        assert!(rig.session.directory_lookups() > before);
        let before = rig.session.directory_lookups();
        exercise_commands(&rig, version).await;
        assert!(rig.session.directory_lookups() > before);
    }
}
