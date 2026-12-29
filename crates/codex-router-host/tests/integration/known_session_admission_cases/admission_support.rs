//! Real-assembly support helpers for `known_session_admission_cases.rs`.

use std::net::SocketAddr;
use std::path::Path;

use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest, RegisterRunReply};
use central_link_client::WelcomeClockAnchor;
use central_link_protocol::{
    DataFrame, LinkFrame, MacCallKind, approval_rpc::ApprovalHolderTarget,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use codex_router_host::CollaborationRuntime;
use codex_router_secret_store::data_key_custody::{KeychainAccess, KeychainAccessError};
use collaboration_central_conformance::{
    approval_link_scenarios::{
        announce_mac_calls, answer_ending, next_ending, raise, receive_frame, register_run,
        require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::OWNER,
};
use collaboration_central_tokio::test_support::{MACHINE_LINK_FIXTURE_MACHINE, MachineLinkFixture};
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    COORDINATION_MCP_PATH, ConversationCloseRequest, ConversationCreateRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, PositiveSeconds, ProviderIdentity,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    SessionId, SessionRef,
};
use reqwest::Client;
use reqwest_websocket::WebSocket;
use router_clock::{ClockInstant, ManualClock, RuntimeClock as _};
use runtime_primitives::SyncTime;
use serde_json::{Value, json};
use switchboard_message_custody::{
    flush_clock::{FlushJitter as _, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use workspace_ids::{ApprovalRequestId, CentralSessionId, MachineId};

const HOLDER_RUN: &str = "019f0000-0000-7000-8000-0000000d2951";

pub(super) const UUID_CLAUDE_PEER_SCRIPT: &str = r#"
const fs = require('node:fs');
const readline = require('node:readline');
const capturePath = process.argv[1];
const ids = [
  '019f0000-0000-7000-8000-00000000c001',
  '019f0000-0000-7000-8000-00000000c002',
];
let seq = 0;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { protocolVersion: 1, agentCapabilities: {
        loadSession: true,
        mcpCapabilities: { http: true }, sessionCapabilities: { close: {} },
      }},
    }) + '\n');
  } else if (msg.method === 'session/new') {
    const sessionId = ids[seq] ?? `019f0000-0000-7000-8000-00000000c0${seq + 10}`;
    seq += 1;
    if (capturePath) {
      fs.appendFileSync(
        capturePath,
        JSON.stringify({ sessionId, mcpServers: msg.params?.mcpServers ?? [] }) + '\n',
      );
    }
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { sessionId, modes: {
        currentModeId: 'plan',
        availableModes: [
          { id: 'plan', name: 'Plan' },
          { id: 'acceptEdits', name: 'Accept edits' },
        ],
      }},
    }) + '\n');
  } else if (msg.method === 'session/prompt') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id, result: { stopReason: 'end_turn' },
    }) + '\n');
  } else if (msg.method === 'session/set_mode' || msg.method === 'session/close') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {} }) + '\n');
  }
});
"#;

pub(super) fn captured_bearer(capture_path: &Path, session_id: &str) -> Result<String, String> {
    let raw = std::fs::read_to_string(capture_path).map_err(|err| format!("{err:?}"))?;
    for line in raw.lines() {
        let value: Value = serde_json::from_str(line).map_err(|err| format!("{err:?}"))?;
        if value.get("sessionId").and_then(Value::as_str) != Some(session_id) {
            continue;
        }
        let Some(servers) = value.get("mcpServers").and_then(Value::as_array) else {
            continue;
        };
        for server in servers {
            let Some(headers) = server.get("headers").and_then(Value::as_array) else {
                continue;
            };
            for header in headers {
                if header.get("name").and_then(Value::as_str) == Some("Authorization")
                    && let Some(val) = header.get("value").and_then(Value::as_str)
                    && let Some(token) = val.strip_prefix("Bearer ")
                {
                    return Ok(token.to_owned());
                }
            }
        }
    }
    Err(format!("no captured bearer for {session_id}"))
}

pub(super) struct FixtureKey;

impl KeychainAccess for FixtureKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

pub(super) struct DelegateHolder {
    socket: WebSocket,
    target: ApprovalHolderTarget,
}

impl DelegateHolder {
    pub(super) async fn open(central: &MachineLinkFixture) -> Result<Self, String> {
        let mut socket = central.connect().await.map_err(|err| format!("{err:?}"))?;
        let welcome = receive_frame(&mut socket)
            .await
            .map_err(|err| format!("{err:?}"))?;
        if !matches!(welcome, LinkFrame::Data(DataFrame::Welcome { .. })) {
            return Err(format!("unexpected welcome frame: {welcome:?}"));
        }
        announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding])
            .await
            .map_err(|err| format!("{err:?}"))?;
        let target = ApprovalHolderTarget {
            organization_id: central.organization_id.clone(),
            machine_id: MACHINE_LINK_FIXTURE_MACHINE
                .parse()
                .map_err(|err| format!("{err:?}"))?,
            enrollment_id: central.enrollment_id.clone(),
            router_run: HOLDER_RUN.parse().map_err(|err| format!("{err:?}"))?,
        };
        let reply = register_run(&mut socket, &target.organization_id, &target.router_run)
            .await
            .map_err(|err| format!("{err:?}"))?;
        if !matches!(reply, RegisterRunReply::Registered {}) {
            return Err(format!("unexpected register_run reply: {reply:?}"));
        }
        Ok(Self { socket, target })
    }

    pub(super) async fn delegate_of(
        &mut self,
        central: &MachineLinkFixture,
        parent: &CentralSessionId,
    ) -> Result<CentralSessionId, String> {
        let (child, _secret) =
            create_bound(&mut self.socket, &self.target.organization_id, 1, None)
                .await
                .map_err(|err| format!("{err:?}"))?;
        let write = |sql: &'static str| Statement {
            sql,
            args: vec![
                SqlValue::Text(parent.as_str().to_owned()),
                SqlValue::Text(child.as_str().to_owned()),
            ],
        };
        let outcome = central
            .host
            .central(&central.organization_id)
            .await
            .map_err(|err| format!("{err:?}"))?
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: [
                    "UPDATE actor_machine_sessions SET session_kind='delegate',creator_kind='session',creator_actor_id=? WHERE central_session_id=?",
                    "INSERT INTO actor_delegates(delegate_session_id,parent_session_id,created_at,updated_at) SELECT central_session_id,?,created_at,updated_at FROM actor_machine_sessions WHERE central_session_id=?",
                ]
                .into_iter()
                .map(|sql| GuardedStatement {
                    statement: write(sql),
                    expect: RowExpectation::Exactly(1),
                })
                .collect(),
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .map_err(|err| format!("{err:?}"))?;
        if !matches!(outcome, BatchOutcome::Applied { .. }) {
            return Err(format!("delegate seed outcome: {outcome:?}"));
        }
        Ok(child)
    }

    pub(super) async fn raise(
        &mut self,
        child: &CentralSessionId,
        ordinal: u16,
    ) -> Result<ApprovalRequestId, String> {
        let request = provider_raise(&self.target, child, ordinal, ProviderAsk::Approval)
            .map_err(|err| format!("{err:?}"))?;
        let request_id = request.request_id().clone();
        let reply = raise(&mut self.socket, &self.target.organization_id, request)
            .await
            .map_err(|err| format!("{err:?}"))?;
        require_receipt(reply).map_err(|err| format!("{err:?}"))?;
        Ok(request_id)
    }

    pub(super) async fn take_ending(&mut self) -> Result<DeliverEndingRequest, String> {
        let (correlation, ending) = next_ending(&mut self.socket, &self.target)
            .await
            .map_err(|err| format!("{err:?}"))?;
        answer_ending(
            &mut self.socket,
            self.target.clone(),
            correlation,
            DeliverEndingReply::Received {},
        )
        .await
        .map_err(|err| format!("{err:?}"))?;
        Ok(ending)
    }
}

pub(super) fn http_client() -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .build()
        .map_err(|err| format!("{err:?}"))
}

pub(super) async fn call_coordination_status(
    client: &Client,
    mcp_addr: SocketAddr,
    bearer: Option<&str>,
    tool: &str,
    arguments: Value,
) -> Result<(u16, String), String> {
    let mut request = client
        .post(format!("http://{mcp_addr}{COORDINATION_MCP_PATH}"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25");
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    let response = request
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
        .map_err(|err| format!("{err:?}"))?;
    let status = response.status().as_u16();
    let text = response.text().await.map_err(|err| format!("{err:?}"))?;
    Ok((status, text))
}

pub(super) async fn call_coordination(
    client: &Client,
    mcp_addr: SocketAddr,
    bearer: Option<&str>,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    let (status, text) =
        call_coordination_status(client, mcp_addr, bearer, tool, arguments).await?;
    if status != 200 {
        return Err(format!("{tool} returned HTTP {status}: {text}"));
    }
    serde_json::from_str(&text).map_err(|err| format!("{err:?} in {text}"))
}

pub(super) fn structured_content(answer: &Value) -> Result<&Value, String> {
    answer
        .pointer("/result/structuredContent")
        .ok_or_else(|| format!("missing structuredContent in {answer}"))
}

pub(super) async fn start_managed_claude(
    runtime: &CollaborationRuntime,
    endpoint: EndpointRef,
    work_dir: &Path,
    op: &str,
) -> Result<SessionRef, String> {
    let supervisor = runtime
        .provider_supervisor_for_test()
        .ok_or_else(|| "missing provider supervisor".to_owned())?;
    let op_id = OperationId::try_from(op.to_owned()).map_err(|err| format!("{err:?}"))?;
    let caller = ProviderIdentity::Session(SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("owner-bootstrap".to_owned())
            .map_err(|err| format!("{err:?}"))?,
    });
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: op_id.clone(),
        endpoint,
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            work_dir.to_string_lossy().into_owned(),
        )
        .map_err(|err| format!("{err:?}"))?,
        created_by: caller.clone(),
        approver: caller,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("acceptEdits".to_owned()),
            model: None,
            effort: None,
            fast: None,
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let workspace = SESSION_WORKSPACE
        .parse()
        .map_err(|err| format!("{err:?}"))?;
    let admitted = supervisor
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(workspace),
            },
        )
        .map_err(|err| format!("admit: {}", err.message()))?;
    supervisor
        .create_admitted_for_test(admitted)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let waited = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: op_id,
            timeout_seconds: PositiveSeconds::try_from(15).map_err(|err| format!("{err:?}"))?,
        })
        .await
        .map_err(|err| format!("{err:?}"))?;
    match waited.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => Ok(target),
        other => Err(format!("expected Created settlement, got {other:?}")),
    }
}

pub(super) async fn close_managed_claude(
    runtime: &CollaborationRuntime,
    target: &SessionRef,
    op: &str,
) -> Result<(), String> {
    let supervisor = runtime
        .provider_supervisor_for_test()
        .ok_or_else(|| "missing provider supervisor".to_owned())?;
    let op_id = OperationId::try_from(op.to_owned()).map_err(|err| format!("{err:?}"))?;
    let operator =
        ProviderIdentity::try_human(OWNER.to_owned()).map_err(|err| format!("{err:?}"))?;
    supervisor
        .close(ConversationCloseRequest {
            operation_id: op_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: operator.clone(),
            approver: operator,
        })
        .await
        .map_err(|err| format!("{err:?}"))?;
    let waited = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: op_id,
            timeout_seconds: PositiveSeconds::try_from(15).map_err(|err| format!("{err:?}"))?,
        })
        .await
        .map_err(|err| format!("{err:?}"))?;
    match waited.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Closed { .. },
        } => Ok(()),
        other => Err(format!("expected Closed settlement, got {other:?}")),
    }
}

fn move_clock(clock: &ManualClock, target: ClockInstant) -> Result<(), String> {
    let step = target.saturating_duration_since(clock.monotonic_now());
    clock.advance(step).map_err(|err| format!("{err:?}"))
}

pub(super) struct MessageDeliveryTarget<'a> {
    pub(super) client: &'a Client,
    pub(super) mcp_addr: SocketAddr,
    pub(super) bearer: Option<&'a str>,
    pub(super) clock: &'a ManualClock,
    pub(super) anchor: WelcomeClockAnchor,
    pub(super) machine: &'a MachineId,
}

pub(super) async fn send_and_wait_for_answer(
    target: &MessageDeliveryTarget<'_>,
    from: &str,
    to: &str,
    body: &str,
) -> Result<Value, String> {
    let sent = call_coordination(
        target.client,
        target.mcp_addr,
        target.bearer,
        "message_send",
        json!({
            "callerSessionId": from,
            "to": {"machineId": target.machine, "sessionId": to},
            "body": body,
        }),
    )
    .await?;
    let content = structured_content(&sent)?;
    if content.get("kind").and_then(Value::as_str) != Some("returned") {
        return Err(format!("message_send did not return: {sent}"));
    }
    let request_id = content
        .pointer("/value/requestId")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing requestId in {sent}"))?
        .to_owned();
    let flush_at_str = content
        .pointer("/value/flushAt")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing flushAt in {sent}"))?;
    let flush_at: chrono::DateTime<chrono::Utc> =
        flush_at_str.parse().map_err(|err| format!("{err:?}"))?;
    let mark = SyncTime::from_unix_millis(flush_at.timestamp_millis());
    let jitter = MachineFlushJitter::new(target.machine);
    let wake = wake_for_mark(target.anchor, mark, jitter.jitter_millis(mark));
    if target.clock.monotonic_now() < wake {
        target.clock.not_due_check_now(wake).await;
    }
    move_clock(target.clock, wake)?;
    loop {
        let status = call_coordination(
            target.client,
            target.mcp_addr,
            target.bearer,
            "message_status",
            json!({"callerSessionId": from, "requestId": request_id}),
        )
        .await?;
        let status_content = structured_content(&status)?;
        match status_content
            .pointer("/value/kind")
            .and_then(Value::as_str)
        {
            Some("refused") => return Ok(status_content.clone()),
            Some("answered") => {
                let delivery_kind = status_content
                    .pointer("/value/delivery/value/kind")
                    .and_then(Value::as_str);
                if matches!(delivery_kind, Some("delivered" | "seen" | "refused")) {
                    return Ok(status_content.clone());
                }
                break;
            }
            Some("inOutbox" | "inFlight") => {}
            other => {
                return Err(format!(
                    "unexpected message_status after flush mark for {request_id}: {other:?} ({status_content})"
                ));
            }
        }
    }
    wait_for_receipt_across_marks(
        target.clock,
        target.anchor,
        target.machine,
        mark,
        || async {
            let status = call_coordination(
                target.client,
                target.mcp_addr,
                target.bearer,
                "message_status",
                json!({"callerSessionId": from, "requestId": request_id}),
            )
            .await?;
            Ok(structured_content(&status)?.clone())
        },
    )
    .await
}

/// Steps from mark to mark until Central reports the recipient receipt (or refusal).
/// The Mac arms a receipt wake at every mark even when no receipt is ready yet, so an
/// early advance can miss a late inbox save; advancing until the following mark is armed
/// lets a receipt that lands a mark late arrive on the next mark with no step counting.
pub(super) async fn wait_for_receipt_across_marks<Ask, Asking>(
    clock: &ManualClock,
    anchor: WelcomeClockAnchor,
    machine: &MachineId,
    flush_mark: SyncTime,
    mut ask_status: Ask,
) -> Result<Value, String>
where
    Ask: FnMut() -> Asking,
    Asking: std::future::Future<Output = Result<Value, String>>,
{
    let jitter = MachineFlushJitter::new(machine);
    let mut receipt_mark = next_mark_after(flush_mark);
    loop {
        let receipt_wake = wake_for_mark(anchor, receipt_mark, jitter.jitter_millis(receipt_mark));
        if clock.monotonic_now() < receipt_wake {
            clock.not_due_check_now(receipt_wake).await;
        }
        move_clock(clock, receipt_wake)?;
        let following_mark = next_mark_after(receipt_mark);
        let following_wake =
            wake_for_mark(anchor, following_mark, jitter.jitter_millis(following_mark));
        if clock.monotonic_now() < following_wake {
            clock.not_due_check_now(following_wake).await;
        }
        let status_content = ask_status().await?;
        if status_content
            .pointer("/value/kind")
            .and_then(Value::as_str)
            == Some("refused")
        {
            return Ok(status_content);
        }
        let delivery_kind = status_content
            .pointer("/value/delivery/value/kind")
            .and_then(Value::as_str);
        if matches!(delivery_kind, Some("delivered" | "seen" | "refused")) {
            return Ok(status_content);
        }
        receipt_mark = following_mark;
    }
}
