//! Shared helpers for the joined Host helper-turn-ended notice integration tests.

use std::path::Path;

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, EndpointRef, OperationId,
    PositiveSeconds, ProviderIdentity, ProviderRequestedPolicy, ProviderRequestedSettings,
    ProviderWorkingDirectory, RouterAccess, SessionRef as HubSessionRef,
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock as _};
use runtime_primitives::{Clock as _, SyncTime};
use serde_json::{Value, json};
use sqlx::{Connection as _, Row as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, MessageInboxRead, MessageUnitPort, SessionId,
    SessionRef as MessageSessionRef,
};
use switchboard_machine_core_store::MACHINE_LOCAL_DATABASE;
use switchboard_message_custody::custody_task::CustodyTaskEvent;
use switchboard_message_custody::flush_marks::{FLUSH_JITTER_MILLIS, next_mark_after};
use switchboard_message_system::{
    MessageSystemStatus,
    test_support::{DriverWait, next_flush},
};
use switchboard_session_events::SESSION_LOG_FILE_NAME;
use switchboard_session_log::SessionLogKey;
use switchboard_session_registration::ProviderStartAuthority;
use workspace_model::central_mail::MessageBody;

use super::super::live_session::create_live_session;
use super::super::read_client::ticket_credential;
use super::super::stack::V10Stack;

pub(super) const YIELDS_AFTER_STEP: usize = 64;
pub(super) const DELIVERY_POLL_ATTEMPTS: usize = 2_000;

fn operation(id: &str) -> OperationId {
    OperationId::try_from(id.to_owned()).expect("operation id")
}

pub(super) fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .expect("manual clock advances");
}

pub(super) fn message_address(stack: &V10Stack, session: &HubSessionRef) -> MessageSessionRef {
    let raw = String::from(session.session_id.clone());
    MessageSessionRef {
        machine_id: stack.machine.clone(),
        session_id: SessionId::try_from(raw).expect("valid message session id"),
    }
}

pub(super) async fn create_delegate_helper(
    stack: &V10Stack,
    parent: &HubSessionRef,
    operation_id: &str,
) -> HubSessionRef {
    let supervisor = stack.supervisor();
    let request = ConversationCreateRequest {
        operation_id: operation(operation_id),
        endpoint: EndpointRef {
            service_id: stack.session.endpoint.service_id.clone(),
            endpoint_id: "claude-local".to_owned().try_into().expect("endpoint"),
        },
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            stack.work_directory().display().to_string(),
        )
        .expect("working directory"),
        created_by: ProviderIdentity::Session(parent.clone()),
        approver: ProviderIdentity::Session(parent.clone()),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".to_owned()),
            model: None,
            effort: None,
            fast: None,
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = supervisor
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Session {
                creator: parent.clone(),
                workspace: Some(SESSION_WORKSPACE.parse().expect("workspace")),
            },
        )
        .unwrap_or_else(|refused| panic!("delegate helper start refused: {}", refused.message()));
    supervisor
        .create_admitted_for_test(admitted)
        .await
        .expect("delegate create submitted");
    let waited = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: operation(operation_id),
            timeout_seconds: PositiveSeconds::try_from(30).expect("seconds"),
        })
        .await
        .expect("wait answered");
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = waited.output
    else {
        panic!("delegate helper was not created: {:?}", waited.output);
    };
    target
}

pub(super) async fn wait_link_at_rest(stack: &V10Stack) {
    let mac = stack
        .mac
        .as_ref()
        .expect("real-recipient stack carries mac handles");
    let mut waits = mac.driver_waits.clone();
    let mut leases = mac.lease_acquisitions.clone();
    loop {
        let now = stack.clock.monotonic_now();
        let driver = *waits.borrow_and_update();
        let lease_counts = *leases.borrow_and_update();
        let status = stack.runtime().message_status();
        let registered_idle = driver == DriverWait::Idle
            && status.is_some_and(|obs| obs.status == MessageSystemStatus::Connected)
            && lease_counts.begun == lease_counts.finished;
        let waiting_ahead = matches!(
            driver,
            DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until }
                if until > now
        );
        if registered_idle || waiting_ahead {
            return;
        }
        let changed = tokio::select! {
            changed = waits.changed() => changed,
            changed = leases.changed() => changed,
        };
        assert!(changed.is_ok(), "link task ended before coming to rest");
    }
}

pub(super) async fn yield_rounds() {
    for _ in 0..YIELDS_AFTER_STEP {
        tokio::task::yield_now().await;
    }
}

pub(super) async fn step_minute_marks(stack: &mut V10Stack, count: usize) -> Vec<CustodyTaskEvent> {
    let mut observed = Vec::new();
    for index in 0..count {
        if index > 0 && index % 4 == 0 {
            stack.renew_mac_credential().await;
        }
        stack.runtime().until_session_log_idle_for_test().await;
        wait_link_at_rest(stack).await;
        let mark = next_mark_after(stack.clock.now());
        let at_mark = stack.clock.wall_deadline(mark);
        move_clock(&stack.clock, at_mark);
        yield_rounds().await;
        stack.runtime().until_session_log_idle_for_test().await;
        wait_link_at_rest(stack).await;

        let in_window = SyncTime::from_unix_millis(mark.unix_millis() + FLUSH_JITTER_MILLIS - 1);
        let in_window_deadline = stack.clock.wall_deadline(in_window);
        move_clock(&stack.clock, in_window_deadline);
        yield_rounds().await;
        stack.runtime().until_session_log_idle_for_test().await;
        wait_link_at_rest(stack).await;

        if let Some(mac) = stack.mac.as_mut() {
            while let Ok(event) = mac.events.try_recv() {
                observed.push(event);
            }
        }
    }
    observed
}

async fn wait_for_queued_outbox_item(stack: &V10Stack) {
    let db_path = stack.work_directory().join(MACHINE_LOCAL_DATABASE);
    for _ in 0..DELIVERY_POLL_ATTEMPTS {
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db_path)
                .read_only(true),
        )
        .await
        .expect("open machine local store read-only");
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM outbox_items WHERE item_state = 'inOutbox'")
                .fetch_one(&mut conn)
                .await
                .expect("query queued outbox items");
        conn.close().await.expect("close read-only outbox");
        if count > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("expected at least one queued outbox_items row before flushing");
}

pub(super) async fn step_mark_expecting_flush(stack: &mut V10Stack) {
    stack.runtime().until_session_log_idle_for_test().await;
    wait_link_at_rest(stack).await;
    wait_for_queued_outbox_item(stack).await;
    let mark = next_mark_after(stack.clock.now());
    let at_mark = stack.clock.wall_deadline(mark);
    move_clock(&stack.clock, at_mark);
    yield_rounds().await;
    let in_window = SyncTime::from_unix_millis(mark.unix_millis() + FLUSH_JITTER_MILLIS - 1);
    let in_window_deadline = stack.clock.wall_deadline(in_window);
    move_clock(&stack.clock, in_window_deadline);
    let report = next_flush(&mut stack.mac.as_mut().expect("mac handles").events).await;
    assert!(
        !report.answered.is_empty(),
        "expected outbox flush to answer queued message: {report:?}"
    );
    yield_rounds().await;
    wait_link_at_rest(stack).await;
}

pub(super) async fn wait_for_direct_inbox_nonempty(
    stack: &V10Stack,
    session: &HubSessionRef,
) -> Vec<String> {
    for _ in 0..DELIVERY_POLL_ATTEMPTS {
        let bodies = read_direct_inbox_bodies(stack, session).await;
        if !bodies.is_empty() {
            return bodies;
        }
        tokio::task::yield_now().await;
    }
    read_direct_inbox_bodies(stack, session).await
}

pub(super) async fn read_direct_inbox_bodies(
    stack: &V10Stack,
    session: &HubSessionRef,
) -> Vec<String> {
    let front = stack.runtime().message_front().expect("message front");
    let admitted =
        AdmittedLocalSession::admitted_by_local_session_directory(message_address(stack, session));
    let page = front
        .read_inbox(&admitted, MessageInboxRead::Recent { limit: 20 })
        .await
        .expect("read inbox");
    page.messages
        .into_iter()
        .filter_map(|record| match record.body {
            MessageBody::Direct { body, .. } => Some(body.as_str().to_owned()),
            MessageBody::Notice { .. }
            | MessageBody::Wake { .. }
            | MessageBody::Automation { .. }
            | MessageBody::DeliveryOutcome { .. } => None,
        })
        .collect()
}

pub(super) fn prompts_sent_to_session(receipt_path: &Path, session_id: &str) -> Vec<String> {
    let content = std::fs::read_to_string(receipt_path).expect("read live agent receipt");
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|frame| {
            frame.get("method").and_then(Value::as_str) == Some("session/prompt")
                && frame.pointer("/params/sessionId").and_then(Value::as_str) == Some(session_id)
        })
        .map(|frame| {
            frame
                .pointer("/params/prompt")
                .and_then(Value::as_array)
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter_map(|block| block.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default()
        })
        .collect()
}

pub(super) async fn load_session(stack: &V10Stack, target: &HubSessionRef, operation_id: &str) {
    let supervisor = stack.supervisor();
    supervisor
        .load(ConversationLoadRequest {
            operation_id: operation(operation_id),
            target: target.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                stack.work_directory().display().to_string(),
            )
            .expect("working directory"),
            requested_by: stack.owner(),
            approver: stack.owner(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
        })
        .await
        .expect("load submitted");
    let waited = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: operation(operation_id),
            timeout_seconds: PositiveSeconds::try_from(30).expect("seconds"),
        })
        .await
        .expect("load wait answered");
    assert!(
        matches!(
            waited.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ),
        "session load did not settle cleanly: {:?}",
        waited.output
    );
}

pub(super) fn cut_off_notice(helper: &HubSessionRef) -> String {
    let target = serde_json::to_string(helper).expect("helper SessionRef serializes");
    format!(
        "Router notice: your helper was cut off because the Router stopped. \
         To go on, load it if it is not loaded, and send it the next prompt, target {target}."
    )
}

pub(super) fn finished_notice(helper: &HubSessionRef) -> String {
    let target = serde_json::to_string(helper).expect("helper SessionRef serializes");
    format!(
        "Router notice: your helper finished its turn. \
         Read what it said with events_observe, target {target} \
         (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
    )
}

/// Extracts the real `Authorization: Bearer ...` header issued to a session on its
/// `router-session` MCP server from `behavior-agent`'s receipt (matching the first `session/new`
/// on initial start, or `session/load` / `session/resume` for `session_id` after restart).
pub(super) fn parent_session_authorization(receipt_path: &Path) -> String {
    let content = std::fs::read_to_string(receipt_path).expect("read live agent receipt");
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|frame| {
            matches!(
                frame.get("method").and_then(Value::as_str),
                Some("session/new" | "session/load" | "session/resume")
            )
        })
        .and_then(|frame| {
            frame
                .pointer("/params/mcpServers")
                .and_then(Value::as_array)
                .and_then(|servers| {
                    servers.iter().find(|server| {
                        server.get("name").and_then(Value::as_str) == Some("router-session")
                    })
                })
                .and_then(|server| server.get("headers").and_then(Value::as_array))
                .and_then(|headers| {
                    headers.iter().find(|header| {
                        header.get("name").and_then(Value::as_str) == Some("Authorization")
                    })
                })
                .and_then(|header| header.get("value").and_then(Value::as_str))
                .map(str::to_owned)
        })
        .expect("parent session/new receipt carries router-session Authorization header")
}

/// Parses the tool name and exact JSON `target` argument straight out of a helper turn notice.
pub(super) fn parse_notice_observe_call(notice: &str) -> (&str, Value) {
    let after_with = notice
        .split_once("Read what it said with ")
        .expect("notice must instruct caller which tool to call")
        .1;
    let (tool, rest) = after_with
        .split_once(", target ")
        .expect("notice must include `, target <json>` arguments for the observe tool");
    let target_json = rest
        .split_once(
            " (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt.",
        )
        .expect(
            "notice must end with ` (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt.`",
        )
        .0;
    let target: Value = serde_json::from_str(target_json).unwrap_or_else(|error| {
        panic!("notice target must be valid JSON ({error}): {target_json}")
    });
    (tool, target)
}

/// Parses the exact `HubSessionRef` target out of a Router-stopped cut-off notice so the joined
/// Host test loads and prompts the helper using the exact target carried in the message.
pub(super) fn parse_cut_off_notice_target(notice: &str) -> HubSessionRef {
    let after_target = notice
        .split_once("To go on, load it if it is not loaded, and send it the next prompt, target ")
        .expect("cut-off notice must include load/prompt target")
        .1;
    let target_json = after_target
        .strip_suffix('.')
        .expect("cut-off notice must end with a period");
    serde_json::from_str(target_json).unwrap_or_else(|error| {
        panic!("cut-off notice target must deserialize as SessionRef ({error}): {target_json}")
    })
}

/// Calls the served MCP tool extracted from the notice as the parent's session and returns the
/// final JSON-RPC response payload, advancing the injected `ManualClock` so `events_observe`
/// settles cleanly with zero wall-clock sleeps.
pub(super) async fn call_served_observe_as_parent(
    stack: &V10Stack,
    tool: &str,
    target: Value,
    parent_authorization: &str,
) -> Value {
    let arguments = json!({
        "target": target,
        "timeoutSeconds": 1,
        "maxEvents": 100,
        "maxBytes": 65_536,
    });
    let call = stack
        .reader
        .call(tool, &arguments, Some(parent_authorization));
    tokio::pin!(call);
    let answer = loop {
        tokio::select! {
            response = &mut call => break response.expect("served observe call answered"),
            () = yield_rounds() => {
                stack
                    .clock
                    .advance(std::time::Duration::from_secs(1))
                    .expect("manual clock advances for observation deadline");
            }
        }
    };
    assert_eq!(
        answer.status, 200,
        "served {tool} call as parent session must succeed: {}",
        answer.body
    );
    if answer.content_type.starts_with("text/event-stream") {
        answer
            .body
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|payload| serde_json::from_str::<Value>(payload).ok())
            .find(|message| message.get("result").is_some() || message.get("error").is_some())
            .unwrap_or_else(|| panic!("SSE stream contained no JSON-RPC response: {}", answer.body))
    } else {
        serde_json::from_str(&answer.body)
            .unwrap_or_else(|error| panic!("invalid JSON-RPC body ({error}): {}", answer.body))
    }
}

pub(super) async fn start_stack_with_parent_and_helper(
    parent_op: &str,
    helper_op: &str,
) -> (V10Stack, HubSessionRef, HubSessionRef, String) {
    let stack = V10Stack::start_live_with_real_recipients().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let parent = create_live_session(&stack, parent_op).await;
    let helper = create_delegate_helper(&stack, &parent, helper_op).await;
    let helper_id = String::from(helper.session_id.clone());
    (stack, parent, helper, helper_id)
}

pub(super) async fn start_runtime_and_inspect(stack: &mut V10Stack) {
    stack.start_runtime().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
}

pub(super) async fn restart_and_inspect(stack: &mut V10Stack) {
    stack.restart().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
}

/// Waits on the session log (with zero wall-clock sleeps) until `helper` has an open turn
/// recorded in `session_turns` and the hub has notified `HelperTurnNotifier`.
pub(super) async fn wait_for_open_helper_turn(
    stack: &V10Stack,
    helper: &HubSessionRef,
) -> (String, String) {
    let key = SessionLogKey::for_hub_session(
        &String::from(helper.endpoint.service_id.clone()),
        &String::from(helper.endpoint.endpoint_id.clone()),
        &String::from(helper.session_id.clone()),
    );
    let db_path = stack.collaboration_directory().join(SESSION_LOG_FILE_NAME);
    loop {
        stack.runtime().until_session_log_idle_for_test().await;
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db_path)
                .read_only(true),
        )
        .await
        .expect("open session log read-only");
        let row = sqlx::query(
            "SELECT turns.history_id, turns.turn_id \
             FROM session_turns AS turns \
             JOIN session_histories AS histories ON histories.history_id = turns.history_id \
             JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
             WHERE headers.session_key = ? AND turns.turn_state = 'open' \
             ORDER BY turns.turn_row_id DESC LIMIT 1",
        )
        .bind(key.as_str())
        .fetch_optional(&mut conn)
        .await
        .expect("query open helper turn");
        conn.close().await.expect("close read-only log");
        if let Some(row) = row {
            yield_rounds().await;
            let history_id: String = row.get(0);
            let turn_id: String = row.get(1);
            return (history_id, turn_id);
        }
        tokio::task::yield_now().await;
    }
}
