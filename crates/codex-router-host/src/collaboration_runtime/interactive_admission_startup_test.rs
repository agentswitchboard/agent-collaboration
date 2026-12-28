//! Directly opened chats admitted through the Host's real operator socket and dispatch,
//! into the shipping collaboration runtime, against a real Tokio Central.
//!
//! Before admission, a Claude Code terminal chat this Mac knows from its live peer record
//! is refused `sessionNotAdmitted` on board, message, wake and schedule calls, and a
//! Cursor chat no source knows is refused `unknownSession`. After `AdmitSession` over
//! `host.sock`, both reach Central with their own bearer tokens: the Cursor chat's direct
//! message is answered by Central, and its board read on `/mcp/workspace` lists the
//! workspace it was admitted to. The same chat is answered without any header, as its own MCP
//! client sends it, a restarted runtime re-binds the tokens from disk, and re-admission still
//! answers while the Central link is down.

use std::{path::Path, sync::Arc};

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::message_tools::{
    MessageSendArguments, MessageSendOutcome, MessageStatusArguments, MessageSubmitRefusal,
    MessageToolRefusal, MessageToolResult, MessageWriteStatus,
};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleListArguments, ScheduleToolRefusal, ScheduleToolResult,
};
use switchboard_coordination_ports::wake_tools::{
    WakeAnswer, WakeSendArguments, WakeToolRefusal, WakeToolResult,
};
use switchboard_message_system::test_support::EnrolledFixtureMac;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::super::{CollaborationRuntime, message_startup::HostMessageSystemFixture};
use super::{HostMessageStartup, start_host_with_providers};
use crate::{
    AdmittedSessionSummary, HostCoordinationPaths, HostInstance, HostTerminalResponse,
    OperatorFrame, OperatorRequest, TerminalClassification,
};

/// A Claude Code terminal chat: this Mac knows it from its live peer record.
pub(super) const CLAUDE_CHAT: &str = "claude-terminal-chat";
/// A directly opened Cursor chat: no source on this Mac knows it.
pub(super) const CURSOR_CHAT: &str = "direct-cursor-chat";
/// After every flush mark the direct message below may need.
const DUE: &str = "2030-03-17T19:00:00Z";

pub(super) fn admission_socket_root() -> tempfile::TempDir {
    // Leave room for the enrolled Mac's /m/codex-native.sock in a long checkout.
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("tmp");
    if std::env::temp_dir().starts_with(&scratch) {
        tempfile::Builder::new()
            .prefix("")
            .rand_bytes(4)
            .tempdir_in(scratch)
            .unwrap()
    } else {
        collaboration_central_tokio::test_support::socket_root().unwrap()
    }
}

pub(super) async fn enroll(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        parent,
        "m",
        clock,
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, bearer) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000ad21")
                .await
                .unwrap();
            central
                .allow_session_workspace(machine.as_str())
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
            )
        },
    )
    .await
}

pub(super) async fn start_runtime(
    root: &Path,
    enrolled: &Arc<EnrolledFixtureMac>,
    link: &DialAddress,
    clock: Arc<ManualClock>,
) -> CollaborationRuntime {
    let enrolled = enrolled.clone();
    let link = link.clone();
    let fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        Box::pin(async move {
            enrolled
                .start_with_events(link, clock, recipients, |_| events)
                .await
                .system
        })
    });
    let startup = HostMessageStartup::new(root.to_owned(), root.join("secrets"))
        .with_fixture(Some(fixture))
        .with_session_key_custody_fixture(super::persisted_wake_startup::test_session_key_custody(
            root.join("secrets"),
        ));
    let cursor = crate::ExternalProviderStartup::unavailable(
        collaboration_protocol::ProviderKind::Cursor,
        "the admitted Cursor chat is not Router-launched".to_owned(),
        "fixture needs no provider process".to_owned(),
    )
    .unwrap();
    start_host_with_providers(root, Some(startup), clock, vec![cursor]).await
}

/// Sends `AdmitSession` over the real `host.sock` while the lifecycle owner's own accept,
/// connection and dispatch path answers it.
pub(super) async fn admit_over_operator_socket(
    root: &Path,
    runtime: &CollaborationRuntime,
    session_id: &str,
    harness: &str,
    approval_id: Option<&str>,
) -> HostTerminalResponse {
    let paths = HostCoordinationPaths::for_router_root(root);
    let instance = HostInstance::acquire(paths.clone()).unwrap();
    let selection = runtime
        .interactive_session_admission()
        .unwrap()
        .workspace_action(crate::WorkspaceAction::Select {
            session_id: session_id.to_owned(),
            harness: harness.to_owned(),
            workspace_id: Some(SESSION_WORKSPACE.parse().unwrap()),
            approval_id: approval_id.map(|id| id.parse().unwrap()),
            cwd: root.display().to_string(),
        })
        .await
        .unwrap();
    let crate::WorkspaceReply::Selected { selection } = selection else {
        panic!("expected selection")
    };
    let request = OperatorRequest::AdmitSession {
        selection: Box::new(selection),
        session_id: session_id.to_owned(),
        workspace_id: SESSION_WORKSPACE.to_owned(),
        harness: Some(harness.to_owned()),
        approval_id: approval_id.map(str::to_owned),
    };
    let operator = async {
        let mut stream = tokio::net::UnixStream::connect(paths.operator_socket())
            .await
            .unwrap();
        stream
            .write_all(&crate::encode_operator_request(&request).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        raw.split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| crate::decode_operator_frame(line).unwrap())
            .collect::<Vec<_>>()
    };
    let (frames, ()) = tokio::join!(
        operator,
        crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange(
            &instance,
            root,
            runtime.interactive_session_admission(),
        )
    );
    let [OperatorFrame::Terminal(terminal)] = frames.as_slice() else {
        panic!("expected exactly one terminal frame: {frames:?}");
    };
    terminal.clone()
}

fn admitted(terminal: &HostTerminalResponse) -> AdmittedSessionSummary {
    assert_eq!(
        terminal.classification(),
        TerminalClassification::Succeeded,
        "{}",
        terminal.message()
    );
    terminal.admitted_session().unwrap().clone()
}

/// The token files under the Router root's `mcp-tokens` directory.
pub(super) fn token_files(root: &Path) -> usize {
    std::fs::read_dir(root.join("mcp-tokens")).map_or(0, Iterator::count)
}

/// Observe the automatic claim before asking the operator socket to confirm it.
pub(super) async fn wait_for_admission_token(root: &Path, session_id: &str) {
    let files = interactive_session_token_file::InteractiveSessionTokenFiles::new(root);
    while files.read(session_id).unwrap().is_none() {
        tokio::task::yield_now().await;
    }
}

/// D119 P1: a first admit over `host.sock` only raises the Mac owner's approval and
/// writes no token; once the owner approves at Central, admitting with that approval
/// id registers the chat.
pub(super) async fn admit_with_owner_approval(
    central: &MachineLinkFixture,
    root: &Path,
    runtime: &CollaborationRuntime,
    session_id: &str,
    harness: &str,
) -> AdmittedSessionSummary {
    let tokens_before = token_files(root);
    let raised = admit_over_operator_socket(root, runtime, session_id, harness, None).await;
    assert_eq!(raised.classification(), TerminalClassification::Succeeded);
    assert!(raised.admitted_session().is_none(), "{}", raised.message());
    let pending = raised.pending_session_admission().unwrap().clone();
    assert_eq!(pending.session_id, session_id);
    assert_eq!(
        token_files(root),
        tokens_before,
        "a pending chat gets no token"
    );
    let approval = pending.approval_id.as_str();
    central.approve_session_as_owner(approval).await.unwrap();
    wait_for_admission_token(root, session_id).await;
    let id = Some(approval);
    admitted(&admit_over_operator_socket(root, runtime, session_id, harness, id).await)
}

pub(super) fn wake_to_self(caller: &str, machine: &workspace_ids::MachineId) -> WakeSendArguments {
    serde_json::from_value(json!({
        "callerSessionId": caller,
        "target": {"machineId": machine, "sessionId": caller},
        "timing": {"kind": "at", "at": DUE},
        "expiry": {"kind": "none"},
        "text": "check the admitted chat",
        "deliveryMode": "auto",
        "onExisting": "refuse",
    }))
    .unwrap()
}

pub(super) fn message(
    caller: &str,
    to: &str,
    machine: &workspace_ids::MachineId,
) -> MessageSendArguments {
    serde_json::from_value(json!({
        "callerSessionId": caller,
        "to": {"machineId": machine, "sessionId": to},
        "body": "hello from an admitted chat",
    }))
    .unwrap()
}

pub(super) fn cadence(
    caller: &str,
) -> switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments {
    switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments {
        caller_session_id: caller.parse().unwrap(),
        cadence: workspace_model::central_mail::NoticeCadence::M25,
        request_id: None,
    }
}

fn schedules(caller: &str) -> ScheduleListArguments {
    serde_json::from_value(json!({"callerSessionId": caller})).unwrap()
}

/// One tool call to `path` on the model-facing listener without any `Authorization` header,
/// as every chat its owner opened sends it.
pub(super) async fn header_free_call(
    runtime: &CollaborationRuntime,
    path: &str,
    tool: &str,
    arguments: Value,
) -> Value {
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{}{path}", runtime.mcp_listen_address(),))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    serde_json::from_slice(&response).unwrap()
}

async fn header_free_wake_list(runtime: &CollaborationRuntime, caller: &str) -> Value {
    header_free_call(
        runtime,
        collaboration_protocol::COORDINATION_MCP_PATH,
        "wake_list",
        json!({"callerSessionId": caller}),
    )
    .await
}

/// Moves the one clock to each later flush mark until Central answers the direct message
/// `request_id`, as custody's outbox flush does. Only the injected clock moves.
pub(super) async fn until_central_answers(
    client: &CollaborationClient,
    clock: &ManualClock,
    caller: &str,
    request_id: workspace_ids::RequestId,
    flush_at: chrono::DateTime<chrono::Utc>,
) -> MessageWriteStatus {
    const FLUSH_MARKS: u32 = 5;
    const STATUS_READS_PER_MARK: u32 = 50;
    let mut mark = flush_at;
    for _ in 0..FLUSH_MARKS {
        let step = (mark - router_clock::RuntimeClock::utc_now(clock))
            .to_std()
            .unwrap_or_default();
        clock.advance(step).unwrap();
        for _ in 0..STATUS_READS_PER_MARK {
            let status = client
                .message_status(MessageStatusArguments {
                    caller_session_id: Some(caller.parse().unwrap()),
                    request_id: request_id.clone(),
                })
                .await
                .unwrap();
            match status {
                MessageToolResult::Returned(answered @ MessageWriteStatus::Answered { .. }) => {
                    return answered;
                }
                MessageToolResult::Returned(
                    MessageWriteStatus::InOutbox { .. } | MessageWriteStatus::InFlight,
                ) => tokio::task::yield_now().await,
                other => panic!("the direct message was not answered by Central: {other:?}"),
            }
        }
        mark += chrono::Duration::seconds(60);
    }
    panic!("Central did not answer the direct message within {FLUSH_MARKS} flush marks");
}

async fn client_with_token(
    root: &Path,
    clock: Arc<ManualClock>,
    token_file: &Path,
) -> CollaborationClient {
    let token = std::fs::read_to_string(token_file).unwrap();
    CollaborationClient::connect_fixture(root, "admitted-chat", clock)
        .await
        .unwrap()
        .with_fixture_bearer_token(token)
}

#[tokio::test]
async fn direct_chats_admitted_over_the_operator_socket_reach_central_and_survive_restart() {
    // Arrange
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = admission_socket_root();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let peers = root.join("peers");
    std::fs::create_dir_all(&peers).unwrap();
    let pid = std::process::id();
    std::fs::write(
        peers.join(format!("{pid}.json")),
        json!({"pid": pid, "sessionId": CLAUDE_CHAT, "startedAt": 4_102_444_800_000_i64})
            .to_string(),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    let unproven = CollaborationClient::connect_fixture(&root, "unproven-chat", clock.clone())
        .await
        .unwrap();

    // Before admission: the known chat is refused as not admitted on every Central family,
    // and the chat no source knows is refused as unknown.
    assert_eq!(
        unproven
            .wake_send(wake_to_self(CLAUDE_CHAT, &machine))
            .await
            .unwrap(),
        WakeToolResult::Refused(WakeToolRefusal::SessionNotAdmitted)
    );
    assert_eq!(
        unproven
            .message_send(message(CLAUDE_CHAT, CURSOR_CHAT, &machine))
            .await
            .unwrap(),
        MessageToolResult::Refused(MessageToolRefusal::Submission(
            MessageSubmitRefusal::SessionNotAdmitted
        ))
    );
    assert_eq!(
        unproven
            .schedule_list(schedules(CLAUDE_CHAT))
            .await
            .unwrap(),
        ScheduleToolResult::Refused(ScheduleToolRefusal::SessionNotAdmitted)
    );
    let board = unproven
        .notice_cadence_set(cadence(CLAUDE_CHAT))
        .await
        .unwrap();
    assert!(!board.result.succeeded());
    assert!(
        serde_json::to_string(&board)
            .unwrap()
            .contains("sessionNotAdmitted"),
        "{board:?}"
    );
    assert_eq!(
        unproven
            .wake_send(wake_to_self(CURSOR_CHAT, &machine))
            .await
            .unwrap(),
        WakeToolResult::Refused(WakeToolRefusal::Caller(
            central_tool_port::MessageCallerRefusal::UnknownSession
        ))
    );

    // An admit without the owner's approval only raises it: the chat stays unadmitted.
    central.seat_owner_for_session_approvals().await.unwrap();
    let raised = admit_over_operator_socket(&root, &runtime, CLAUDE_CHAT, "claude", None).await;
    let raised = raised.pending_session_admission().unwrap().clone();
    assert_eq!(token_files(&root), 0);
    assert_eq!(
        unproven
            .wake_send(wake_to_self(CLAUDE_CHAT, &machine))
            .await
            .unwrap(),
        WakeToolResult::Refused(WakeToolRefusal::SessionNotAdmitted)
    );
    // An unapproved approval id registers nothing.
    let id = Some(raised.approval_id.as_str());
    let unapproved = admit_over_operator_socket(&root, &runtime, CLAUDE_CHAT, "claude", id).await;
    assert_eq!(
        unapproved.classification(),
        TerminalClassification::Succeeded
    );
    assert!(unapproved.admitted_session().is_none());
    assert_eq!(
        unapproved.pending_session_admission().unwrap().approval_id,
        raised.approval_id
    );
    assert_eq!(token_files(&root), 0);

    // Act: admit both chats through `host.sock` with their owner's approval.
    let claude = admit_with_owner_approval(&central, &root, &runtime, CLAUDE_CHAT, "claude").await;
    let cursor = admit_with_owner_approval(&central, &root, &runtime, CURSOR_CHAT, "cursor").await;

    // Assert: each chat reaches Central with its own bearer token.
    assert!(claude.already_admitted && cursor.already_admitted);
    assert_eq!(cursor.endpoint_id, "cursor-local");
    let claude_client = client_with_token(&root, clock.clone(), &claude.token_file_path).await;
    let cursor_client = client_with_token(&root, clock.clone(), &cursor.token_file_path).await;

    // The Cursor chat's direct message leaves the outbox and Central answers it, before any
    // wake below falls due.
    let sent = cursor_client
        .message_send(message(CURSOR_CHAT, CLAUDE_CHAT, &machine))
        .await
        .unwrap();
    let MessageToolResult::Returned(MessageSendOutcome::InOutbox {
        request_id,
        flush_at,
    }) = sent
    else {
        panic!("cursor message: {sent:?}");
    };
    let answered =
        until_central_answers(&cursor_client, &clock, CURSOR_CHAT, request_id, flush_at).await;
    assert!(
        matches!(answered, MessageWriteStatus::Answered { .. }),
        "{answered:?}"
    );

    // Its board read on `/mcp/workspace` reaches Central and lists the admitted workspace.
    let workspaces = cursor_client
        .workspace_list(
            serde_json::from_value(json!({
                "callerSessionId": CURSOR_CHAT,
                "includeArchived": false,
                "cursor": {"order": "oldestFirst", "position": null},
                "limit": 20,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(workspaces.result.succeeded(), "{workspaces:?}");
    let listed = serde_json::to_string(&workspaces).unwrap();
    assert!(listed.contains(r#""state":"answered""#), "{listed}");
    assert!(listed.contains(SESSION_WORKSPACE), "{listed}");

    for (client, chat) in [(&claude_client, CLAUDE_CHAT), (&cursor_client, CURSOR_CHAT)] {
        let woke = client
            .wake_send(wake_to_self(chat, &machine))
            .await
            .unwrap();
        assert!(
            matches!(woke, WakeToolResult::Returned(WakeAnswer::Created { .. })),
            "{chat} wake: {woke:?}"
        );
        let board = client.notice_cadence_set(cadence(chat)).await.unwrap();
        assert!(board.result.succeeded(), "{chat} board: {board:?}");
        let listed = client.schedule_list(schedules(chat)).await.unwrap();
        assert!(
            matches!(listed, ScheduleToolResult::Returned(_)),
            "{chat} schedules: {listed:?}"
        );
    }
    let listed = header_free_wake_list(&runtime, CURSOR_CHAT).await;
    assert_eq!(
        listed.pointer("/result/structuredContent/kind"),
        Some(&json!("returned")),
        "{listed}"
    );

    // A restarted runtime re-binds the admitted chats' tokens from the Router root.
    drop((unproven, claude_client, cursor_client));
    runtime.shutdown().await.unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    let cursor_client = client_with_token(&root, clock.clone(), &cursor.token_file_path).await;
    let listed = cursor_client
        .schedule_list(schedules(CURSOR_CHAT))
        .await
        .unwrap();
    assert!(
        matches!(listed, ScheduleToolResult::Returned(_)),
        "after restart: {listed:?}"
    );
    let listed = header_free_wake_list(&runtime, CURSOR_CHAT).await;
    assert_eq!(
        listed.pointer("/result/structuredContent/kind"),
        Some(&json!("returned")),
        "after restart: {listed}"
    );

    // Re-admission confirms the stored credential without Central.
    drop(cursor_client);
    central.close().await.unwrap();
    let again =
        admitted(&admit_over_operator_socket(&root, &runtime, CURSOR_CHAT, "cursor", None).await);
    assert!(again.already_admitted);
    assert_eq!(again.central_session_id, cursor.central_session_id);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cold_offline_startup_reloads_persisted_tokens_and_confirms_without_connected_link() {
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = admission_socket_root();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();

    // Admit while using production root layout (`secrets_root == root`) so the active
    // enrollment and the interactive session credential share one `credentials.sqlite`.
    let online_fixture = HostMessageSystemFixture::new({
        let enrolled = enrolled.clone();
        let link = link.clone();
        move |_, clock, recipients, events| {
            let enrolled = enrolled.clone();
            let link = link.clone();
            Box::pin(async move {
                enrolled
                    .start_with_events(link, clock, recipients, |_| events)
                    .await
                    .system
            })
        }
    });
    let online_startup = HostMessageStartup::new(root.clone(), root.clone())
        .with_fixture(Some(online_fixture))
        .with_session_key_custody_fixture(super::persisted_wake_startup::test_session_key_custody(
            root.join("secrets"),
        ));
    let cursor = crate::ExternalProviderStartup::unavailable(
        collaboration_protocol::ProviderKind::Cursor,
        "not Router-launched".to_owned(),
        "fixture".to_owned(),
    )
    .unwrap();
    let runtime =
        start_host_with_providers(&root, Some(online_startup), clock.clone(), vec![cursor]).await;
    central.seat_owner_for_session_approvals().await.unwrap();
    let admitted_cursor =
        admit_with_owner_approval(&central, &root, &runtime, CURSOR_CHAT, "cursor").await;
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();

    // Restart with Central unreachable and the real `MessageSystem::start` (no fixture):
    // `current_local_enrollment()` stays `None` because no link ever connects, yet startup
    // reads the durable Active enrollment, binds the stored token and believes the chat.
    let offline_startup = HostMessageStartup::new(root.clone(), root.clone())
        .with_session_key_custody_fixture(super::persisted_wake_startup::test_session_key_custody(
            root.join("secrets"),
        ));
    let cursor = crate::ExternalProviderStartup::unavailable(
        collaboration_protocol::ProviderKind::Cursor,
        "not Router-launched".to_owned(),
        "fixture".to_owned(),
    )
    .unwrap();
    let offline_runtime =
        start_host_with_providers(&root, Some(offline_startup), clock.clone(), vec![cursor]).await;

    let offline = header_free_wake_list(&offline_runtime, CURSOR_CHAT).await;
    assert_eq!(
        offline.pointer("/result/structuredContent/value/kind"),
        Some(&json!("noCentralLink")),
        "a cold offline startup knows the chat and says that only Central is missing: {offline}"
    );
    let confirmed = admitted(
        &admit_over_operator_socket(&root, &offline_runtime, CURSOR_CHAT, "cursor", None).await,
    );
    assert!(confirmed.already_admitted);
    assert_eq!(
        confirmed.central_session_id,
        admitted_cursor.central_session_id
    );
    offline_runtime.shutdown().await.unwrap();
}
