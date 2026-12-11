//! The session command tools on the real `/mcp/session` listener (`mac-cutover/DEL-16`), over a
//! real ticket authority feed, real ML-DSA-65 tickets, real local owner proofs, a real session
//! log and the Router's real command owner over it. Only the agent behind the session and
//! Central's list are stand-ins: the agent always has a turn running, and Central's list keeps
//! every title it is given.

use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, PoisonError};

use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, OperationId, UuidIdentity};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, CancelStageRequest,
    CommandAction, CommandRequest, FinalizeStageRequest, PromptSettings, ReadContractVersion,
    RequestStatusRequest, StagedVerb,
};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, CentralRefused, CentralSessionCommandPort,
    CommandAgentPort, CommandLimits, CommandServiceParts, ForkOutcome, ForkedChild, NoCommandSteps,
    PlacementOutcome, PortCall, RestoreOutcome, SessionCommandService, StopOutcome, sha256_hex,
};
use switchboard_session_events::SessionLogKey;
use switchboard_session_payloads::{ItemId, TurnId};
use switchboard_session_read_service::ReadLimits;
use switchboard_session_read_service::test_support::OneSessionReader;
use workspace_ids::CentralSessionId;

use super::rig::{ReadRig, structured, ticket};
use crate::api_test_harness::TEST_SERVICE_ID;
use crate::read_ticket_fixture::{MACHINE, NOW_MS, OWNER, ReadTicketFixture, v7};

const COMMAND_TOOLS: [&str; 7] = [
    "session_command_submit",
    "session_command_stage_begin",
    "session_command_stage_append",
    "session_command_stage_finalize",
    "session_command_stage_cancel",
    "session_command_status",
    "session_command_body_range",
];
const STAGED_TEXT: &str = "a prompt sent in pieces";

/// The agent behind the session: a turn is always running, so a queued prompt waits.
struct AgentWithRunningTurn;

fn running_turn() -> TurnId {
    "turn-running".parse().expect("turn id")
}

impl CommandAgentPort for AgentWithRunningTurn {
    fn live_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        Box::pin(async {
            Some(AgentLiveState {
                loaded: true,
                running_turn: Some(running_turn()),
                capabilities: AgentCapabilities::default(),
            })
        })
    }

    fn start_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
        _prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(async { PlacementOutcome::Lost })
    }

    fn steer_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
        _prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(async { PlacementOutcome::Lost })
    }

    fn interrupt_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome> {
        Box::pin(async { StopOutcome::Lost })
    }

    fn restore_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome> {
        Box::pin(async { RestoreOutcome::Lost })
    }

    fn fork_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        Box::pin(async { ForkOutcome::Unsupported })
    }
}

/// Central's list: every title the command owner published to it, in order.
#[derive(Default)]
struct CentralTitles(Mutex<Vec<String>>);

impl CentralTitles {
    fn published(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl CentralSessionCommandPort for CentralTitles {
    fn publish_title<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(title.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn register_forked_session<'call>(
        &'call self,
        _child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        Box::pin(async { Err(CentralRefused("no forks in this rig".to_owned())) })
    }
}

/// The Router's real command owner over the rig's session log, directory and release gate.
fn command_owner(
    session: &OneSessionReader,
    feed: &ReadTicketFixture,
    central: Arc<CentralTitles>,
) -> SessionCommandService {
    SessionCommandService::new(CommandServiceParts {
        writer: session.writer(),
        directory: session.directory(),
        gate: Arc::clone(feed.gate.gate()),
        agent: Arc::new(AgentWithRunningTurn),
        central,
        clock: feed.clock.clone(),
        machine_id: MACHINE.parse().expect("machine"),
        router_run_id: v7(0xf9a2).parse().expect("run"),
        limits: CommandLimits::default(),
        steps: Arc::new(NoCommandSteps),
    })
}

/// A listener over `feed` whose one session is bound to workspace `bound_to` (or none), serving
/// the command owner and taking agents' sessions from `agent_tokens`.
async fn command_rig(
    feed: ReadTicketFixture,
    bound_to: Option<u16>,
    agent_tokens: Option<Arc<SessionMcpTokenRegistry>>,
) -> (ReadRig, Arc<CentralTitles>) {
    let central = Arc::new(CentralTitles::default());
    let owner_central = Arc::clone(&central);
    let rig = ReadRig::open_serving(
        feed,
        None,
        ReadLimits::default(),
        bound_to,
        agent_tokens.map(|registry| registry as _),
        move |session, feed| Some(command_owner(session, feed, owner_central)),
    )
    .await;
    (rig, central)
}

fn local_owner(rig: &ReadRig) -> (&'static str, String) {
    (
        AUTHORIZATION.as_str(),
        format!("LocalOwner {}", rig.owner_proof()),
    )
}

fn rename(rig: &ReadRig, request: u16, title: &str) -> Value {
    serde_json::to_value(CommandRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        request_id: v7(request).parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: NOW_MS + 60_000,
        action: CommandAction::RenameSession {
            title: title.to_owned(),
        },
    })
    .expect("command request")
}

fn begin_stage(rig: &ReadRig, request: u16) -> Value {
    serde_json::to_value(BeginStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        request_id: v7(request).parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: NOW_MS + 60_000,
        verb: StagedVerb::Queue,
        settings: PromptSettings::unchanged(),
        encoded_len: NonZeroU64::new(u64::try_from(STAGED_TEXT.len()).expect("len"))
            .expect("positive"),
        sha256_hex: sha256_hex(STAGED_TEXT.as_bytes()),
        media_type: "text/plain".to_owned(),
        name: "prompt.txt".to_owned(),
        is_text: true,
    })
    .expect("begin request")
}

fn append_piece(rig: &ReadRig, stage_id: &str) -> Value {
    serde_json::to_value(AppendStagePieceRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        stage_id: stage_id.parse().expect("stage id"),
        offset: 0,
        piece: STAGED_TEXT.to_owned(),
    })
    .expect("append request")
}

fn finalize_stage(rig: &ReadRig, stage_id: &str) -> Value {
    serde_json::to_value(FinalizeStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        stage_id: stage_id.parse().expect("stage id"),
    })
    .expect("finalize request")
}

fn cancel_stage(rig: &ReadRig, stage_id: &str) -> Value {
    serde_json::to_value(CancelStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        stage_id: stage_id.parse().expect("stage id"),
    })
    .expect("cancel request")
}

fn status(rig: &ReadRig, request: u16) -> Value {
    serde_json::to_value(RequestStatusRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        request_id: v7(request).parse().expect("request id"),
    })
    .expect("status request")
}

fn body_range(rig: &ReadRig) -> Value {
    serde_json::to_value(BodyRangeRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::FIRST,
        blob_id: v7(0xb10b).parse().expect("blob id"),
        offset: 0,
        max_bytes: 1024.try_into().expect("bytes"),
    })
    .expect("body range request")
}

/// Well-formed arguments for every command tool, a stage the Router never made included.
fn every_tool_call(rig: &ReadRig) -> Vec<(&'static str, Value)> {
    let unknown_stage = v7(0x57a6);
    vec![
        (COMMAND_TOOLS[0], rename(rig, 0x5001, "never renamed")),
        (COMMAND_TOOLS[1], begin_stage(rig, 0x5002)),
        (COMMAND_TOOLS[2], append_piece(rig, &unknown_stage)),
        (COMMAND_TOOLS[3], finalize_stage(rig, &unknown_stage)),
        (COMMAND_TOOLS[4], cancel_stage(rig, &unknown_stage)),
        (COMMAND_TOOLS[5], status(rig, 0x5001)),
        (COMMAND_TOOLS[6], body_range(rig)),
    ]
}

/// What each tool answers a caller it never asks the command owner for: its one refusal.
fn refusal_of(tool: &str) -> Value {
    let refused = json!({"kind": "refused"});
    match tool {
        "session_command_stage_begin"
        | "session_command_stage_append"
        | "session_command_stage_cancel" => json!({"kind": "command", "response": refused}),
        "session_command_body_range" => json!({"kind": "ending", "ending": refused}),
        _ => refused,
    }
}

/// What each tool answers when the authority cannot check the caller's ticket now.
fn unavailable_of(tool: &str) -> Value {
    let unavailable = json!({"kind": "unavailable", "reason": "authorityUnavailable"});
    match tool {
        "session_command_stage_begin"
        | "session_command_stage_append"
        | "session_command_stage_cancel" => json!({"kind": "command", "response": unavailable}),
        "session_command_body_range" => json!({
            "kind": "preTargetEnding",
            "ending": {"kind": "unavailable", "machineId": MACHINE, "reason": "authorityUnavailable"},
        }),
        _ => unavailable,
    }
}

/// An agent session's `Bearer` token, bound to a session the Router holds.
fn agent_bearer(registry: &SessionMcpTokenRegistry) -> (&'static str, String) {
    let endpoint = EndpointRef {
        service_id: UuidIdentity::try_from(TEST_SERVICE_ID.to_owned()).expect("service uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
    };
    let pending = registry
        .mint_pending(endpoint.clone(), OperationId::generate(), None)
        .expect("mint pending");
    let session = collaboration_protocol::SessionRef {
        endpoint,
        session_id: collaboration_protocol::SessionId::try_from("agent-session".to_owned())
            .expect("session id"),
    };
    let token = pending.bearer_token().to_owned();
    assert!(registry.bind_pending(&pending.handle(), session));
    (AUTHORIZATION.as_str(), format!("Bearer {token}"))
}

#[tokio::test]
async fn the_session_endpoint_lists_the_command_tools_and_no_other_endpoint_does() {
    let (rig, _) = command_rig(ReadTicketFixture::synced(2), None, None).await;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let listed = |answer: &Value, name: &str| -> Option<Value> {
        answer["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|tool| tool["name"] == name)
            .cloned()
    };
    let (_, session) = rig.api.post_to(McpEndpoint::Session, &list).await;
    let (_, coordination) = rig.api.post_to(McpEndpoint::Coordination, &list).await;
    let (_, workspace) = rig.api.post_to(McpEndpoint::Workspace, &list).await;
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
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let (rig, central) = command_rig(
        ReadTicketFixture::synced(2),
        None,
        Some(Arc::clone(&registry)),
    )
    .await;
    let over_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES + 1);
    let callers = [
        ("no credential", vec![]),
        ("agent session", vec![agent_bearer(&registry)]),
        ("refused ticket", vec![ticket(&over_cap)]),
    ];
    for (caller, headers) in callers {
        for (tool, arguments) in every_tool_call(&rig) {
            let (status, content_type, body) = rig.call(tool, &arguments, &headers).await;
            assert_eq!(
                (status, content_type.as_str()),
                (200, "application/json"),
                "{caller} {tool}: {body}"
            );
            assert_eq!(structured(&body), refusal_of(tool), "{caller} {tool}");
        }
    }
    assert_eq!(central.published(), Vec::<String>::new());
}

#[tokio::test]
async fn a_ticket_the_authority_cannot_check_now_is_unavailable_on_every_command_tool() {
    let (rig, central) = command_rig(ReadTicketFixture::unsynced(), Some(1), None).await;
    let token = ReadTicketFixture::ticket(OWNER, 1);
    for (tool, arguments) in every_tool_call(&rig) {
        let (_, _, body) = rig.call(tool, &arguments, &[ticket(&token)]).await;
        assert_eq!(structured(&body), unavailable_of(tool), "{tool}: {body}");
    }
    assert_eq!(central.published(), Vec::<String>::new());
}

/// A workspace ticket grants reading only (sign-in admits `read_sessions`, never
/// `drive_sessions`): the command owner refuses its command and answers its body range read.
#[tokio::test]
async fn a_ticket_that_reads_but_cannot_drive_is_refused_a_command_and_reads_a_body_range() {
    let (rig, central) = command_rig(ReadTicketFixture::synced(2), Some(2), None).await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let (_, _, body) = rig
        .call(
            "session_command_submit",
            &rename(&rig, 0x5101, "not yours to rename"),
            &[ticket(&token)],
        )
        .await;
    assert_eq!(structured(&body), json!({"kind": "refused"}), "{body}");
    assert_eq!(central.published(), Vec::<String>::new());
    let (_, _, body) = rig
        .call(
            "session_command_body_range",
            &body_range(&rig),
            &[ticket(&token)],
        )
        .await;
    let range = structured(&body);
    assert_eq!(range["kind"], "ok", "{body}");
    assert_eq!(range["body"], json!({"kind": "notFound"}), "{body}");
}

/// The local owner drives a session bound to no workspace through every command tool, end to
/// end through the Router's command owner and its session log.
#[tokio::test]
async fn the_local_owner_drives_an_unbound_session_through_every_command_tool() {
    let (rig, central) = command_rig(ReadTicketFixture::synced(2), None, None).await;
    let owner = [local_owner(&rig)];
    let call = async |tool: &str, arguments: Value| -> Value {
        let (status, content_type, body) = rig.call(tool, &arguments, &owner).await;
        assert_eq!(
            (status, content_type.as_str()),
            (200, "application/json"),
            "{tool}: {body}"
        );
        structured(&body)
    };

    let renamed = call(
        "session_command_submit",
        rename(&rig, 0x5201, "dunlin notes"),
    )
    .await;
    assert_eq!(renamed["kind"], "answered", "{renamed}");
    assert_eq!(renamed["ending"]["kind"], "renamed", "{renamed}");
    assert_eq!(renamed["ending"]["title"], "dunlin notes", "{renamed}");
    assert_eq!(central.published(), vec!["dunlin notes".to_owned()]);
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (_, tools) = rig.api.post_to(McpEndpoint::Session, &list).await;
    let submit_output = tools["result"]["tools"]
        .as_array()
        .expect("tools")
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

    let range = call("session_command_body_range", body_range(&rig)).await;
    assert_eq!(range["kind"], "ok", "{range}");
}

#[path = "session_command_dispatch_tests.rs"]
mod dispatch_cases;
