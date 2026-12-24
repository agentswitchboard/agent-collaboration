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
    CommandRequest, FinalizeStageRequest, RequestStatusRequest,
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
    let owner = [local_owner(&rig)];
    let call = async |tool: &str, arguments: Value| -> Value {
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
        rename(&rig, 0x5201, "dunlin notes"),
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

    let asked = call("session_command_status", status(&rig, 0x5201)).await;
    assert_eq!(asked["kind"], "answered", "{asked}");
    assert_eq!(asked["outcome"]["kind"], "onRecord", "{asked}");
    assert_eq!(asked["outcome"]["standing"], "ended", "{asked}");

    let staging = call("session_command_stage_begin", begin_stage(&rig, 0x5202)).await;
    assert_eq!(staging["kind"], "staging", "{staging}");
    assert_eq!(staging["receivedBytes"], 0, "{staging}");
    let stage_id = staging["stageId"].as_str().expect("stage id").to_owned();
    let appended = call(
        "session_command_stage_append",
        append_piece(&rig, &stage_id),
    )
    .await;
    assert_eq!(appended["kind"], "staging", "{appended}");
    assert_eq!(appended["receivedBytes"], STAGED_TEXT.len(), "{appended}");
    let finalized = call(
        "session_command_stage_finalize",
        finalize_stage(&rig, &stage_id),
    )
    .await;
    assert_eq!(finalized["kind"], "answered", "{finalized}");
    assert_eq!(finalized["ending"]["kind"], "queued", "{finalized}");
    let queued = call("session_command_status", status(&rig, 0x5202)).await;
    assert_eq!(queued["outcome"]["standing"], "queued", "{queued}");

    let abandoned = call("session_command_stage_begin", begin_stage(&rig, 0x5203)).await;
    let abandoned_id = abandoned["stageId"].as_str().expect("stage id").to_owned();
    let cancelled = call(
        "session_command_stage_cancel",
        cancel_stage(&rig, &abandoned_id),
    )
    .await;
    assert_eq!(cancelled["kind"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["stageId"], abandoned_id.as_str(), "{cancelled}");

    let range = call(
        "session_command_body_range",
        body_range(&rig, &unknown_blob()),
    )
    .await;
    assert_eq!(range["kind"], "ok", "{range}");
}

#[tokio::test]
async fn session_tools_require_the_served_read_version_before_lookup() {
    use switchboard_session_calls::{FollowRequest, FollowStart, ReadContractVersion};
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let owner = [local_owner(&rig)];
    let current = ReadContractVersion::SERVED;
    assert_eq!(current.get(), 2);
    let follow = serde_json::to_value(FollowRequest {
        address: rig.session.address().clone(),
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: current,
    })
    .expect("follow");
    let inspect = json!({"address":rig.session.address(),"readVersion":current});
    let mut calls = every_tool_call(&rig);
    calls.extend([
        ("session_read_inspect", inspect.clone()),
        ("session_read_follow", follow),
    ]);
    for (tool, mut body) in calls {
        for version in [1, 99] {
            body["readVersion"] = json!(version);
            let mut missing = body.clone();
            missing["address"]["sessionId"] = json!("missing");
            for args in [&body, &missing] {
                let response = rig
                    .tool_request(tool, args, &owner)
                    .send()
                    .await
                    .expect("POST");
                let wire: Value =
                    serde_json::from_str(&response.text().await.expect("body")).expect("RPC");
                assert_eq!(
                    wire,
                    json!({"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"send readVersion 2"}}),
                    "{tool}"
                );
            }
        }
    }
    let (_, _, served) = rig.call("session_read_inspect", &inspect, &owner).await;
    assert_eq!(served["kind"], "ok", "{served}");
    let (_, _, reply) = rig
        .call(
            "session_command_submit",
            &rename(&rig, 0x5201, "version two"),
            &owner,
        )
        .await;
    assert_eq!(reply["ending"]["kind"], "renamed", "{reply}");
}
