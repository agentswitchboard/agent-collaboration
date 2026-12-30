//! Shared helpers for the joined Host helper-turn-ended notice integration tests.

use router_clock::ClockNow as _;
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
use serde_json::Value;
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

fn operation(id: &str) -> OperationId {
    OperationId::try_from(id.to_owned()).expect("operation id")
}

fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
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
        session_kind: None,
    };
    let admitted = supervisor
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Session {
                session_kind: collaboration_protocol::RequestedSessionKind::Delegate,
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

pub(super) fn assert_stack_alive(stack: &V10Stack, context: &str) {
    let mac = stack
        .mac
        .as_ref()
        .expect("real-recipient stack carries mac handles");
    assert!(
        !mac.events.is_closed(),
        "custody event channel closed while {context}"
    );
    assert!(
        mac.driver_waits.has_changed().is_ok(),
        "link driver stopped while {context}"
    );
    assert!(
        stack.runtime().message_status().is_some(),
        "message system stopped while {context}"
    );
}

async fn wait_for_queued_outbox_item(stack: &V10Stack) {
    let db_path = stack.work_directory().join(MACHINE_LOCAL_DATABASE);
    loop {
        assert_stack_alive(stack, "waiting for queued outbox item");
        stack.runtime().until_session_log_idle_for_test().await;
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
}

pub(super) async fn step_mark_expecting_flush(stack: &mut V10Stack) {
    stack.runtime().until_session_log_idle_for_test().await;
    wait_link_at_rest(stack).await;
    wait_for_queued_outbox_item(stack).await;
    let mark = next_mark_after(stack.clock.now());
    let at_mark = stack.clock.wall_deadline(mark);
    stack.clock.not_due_check_now(at_mark).await;
    move_clock(&stack.clock, at_mark);
    // Let HandoverRunner finish this mark and park on the following mark before crossing into the
    // flush jitter window, so it cannot wake mid-flush and race with a later mark advance.
    let following = next_mark_after(mark);
    let at_following = stack.clock.wall_deadline(following);
    stack.clock.not_due_check_now(at_following).await;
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

/// Advances the injected `ManualClock` to the exact next minute mark once `HandoverRunner` is
/// parked on it, then holds the clock at that mark so live ACP delivery cannot hit `visit_deadline`.
pub(super) async fn trigger_next_handover_mark(stack: &mut V10Stack) {
    stack.runtime().until_session_log_idle_for_test().await;
    wait_link_at_rest(stack).await;
    let mark = next_mark_after(stack.clock.now());
    let at_mark = stack.clock.wall_deadline(mark);
    stack.clock.not_due_check_now(at_mark).await;
    move_clock(&stack.clock, at_mark);
}

pub(super) async fn wait_for_direct_inbox_nonempty(
    stack: &V10Stack,
    session: &HubSessionRef,
) -> Vec<String> {
    loop {
        assert_stack_alive(stack, "waiting for parent inbox message");
        let bodies = read_direct_inbox_bodies(stack, session).await;
        if !bodies.is_empty() {
            return bodies;
        }
        tokio::task::yield_now().await;
    }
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
        assert_stack_alive(stack, "waiting for open helper turn");
        stack.runtime().until_session_log_idle_for_test().await;
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db_path)
                .read_only(true),
        )
        .await
        .expect("open session log read-only");
        let row = sqlx::query(
            "SELECT turns.history_id, turns.turn_id, turns.turn_state \
             FROM session_turns AS turns \
             JOIN session_histories AS histories ON histories.history_id = turns.history_id \
             JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
             WHERE headers.session_key = ? \
             ORDER BY turns.turn_row_id DESC LIMIT 1",
        )
        .bind(key.as_str())
        .fetch_optional(&mut conn)
        .await
        .expect("query open helper turn");
        conn.close().await.expect("close read-only log");
        if let Some(row) = row {
            let history_id: String = row.get(0);
            let turn_id: String = row.get(1);
            let turn_state: String = row.get(2);
            assert_eq!(
                turn_state, "open",
                "helper turn {turn_id} settled as {turn_state:?} instead of staying open"
            );
            yield_rounds().await;
            return (history_id, turn_id);
        }
        tokio::task::yield_now().await;
    }
}
