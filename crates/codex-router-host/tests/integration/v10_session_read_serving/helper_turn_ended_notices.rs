//! Joined Host tests for T-0286 ("a Lead is told when its helper's turn ends") on one injected
//! `ManualClock`, real Tokio Central, real `CombinedRecipientSessionDirectory`, and real
//! `HostPushDelivery` (`DESIGN-2.md` §10).

use std::path::Path;
use std::sync::Arc;

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, PositiveSeconds, ProviderIdentity,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    SessionRef as HubSessionRef,
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock as _};
use runtime_primitives::{Clock as _, SyncTime};
use serde_json::Value;
use sqlx::{Connection as _, Row as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MessageInboxRead, MessageUnitPort, PostText,
    RequestId, SessionId, SessionRef as MessageSessionRef,
};
use switchboard_message_custody::custody_task::CustodyTaskEvent;
use switchboard_message_custody::flush_marks::{FLUSH_JITTER_MILLIS, next_mark_after};
use switchboard_message_system::{MessageSystemStatus, test_support::DriverWait};
use switchboard_session_events::{RecordingBudget, SESSION_LOG_FILE_NAME, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};
use switchboard_session_registration::ProviderStartAuthority;
use tokio_util::sync::CancellationToken;
use workspace_model::central_mail::MessageBody;

use super::live_session::{create_live_session, prompt, submit_prompt};
use super::read_client::ticket_credential;
use super::stack::V10Stack;

const YIELDS_AFTER_STEP: usize = 64;

fn operation(id: &str) -> OperationId {
    OperationId::try_from(id.to_owned()).expect("operation id")
}

fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .expect("manual clock advances");
}

fn message_address(stack: &V10Stack, session: &HubSessionRef) -> MessageSessionRef {
    let raw = String::from(session.session_id.clone());
    MessageSessionRef {
        machine_id: stack.machine.clone(),
        session_id: SessionId::try_from(raw).expect("valid message session id"),
    }
}

async fn create_delegate_helper(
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

async fn wait_link_at_rest(stack: &V10Stack) {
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

async fn yield_rounds() {
    for _ in 0..YIELDS_AFTER_STEP {
        tokio::task::yield_now().await;
    }
}

async fn step_minute_marks(stack: &mut V10Stack, count: usize) -> Vec<CustodyTaskEvent> {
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

        let after_jitter =
            SyncTime::from_unix_millis(mark.unix_millis() + FLUSH_JITTER_MILLIS + 100);
        let after_deadline = stack.clock.wall_deadline(after_jitter);
        move_clock(&stack.clock, after_deadline);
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

async fn read_direct_inbox_bodies(stack: &V10Stack, session: &HubSessionRef) -> Vec<String> {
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

fn prompts_sent_to_session(receipt_path: &Path, session_id: &str) -> Vec<String> {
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

/// Joined Host, injected clock (`DESIGN-2.md` §10):
/// 1. A delegate helper finishes one real turn. Over 10 minute marks on the injected clock, the
///    parent's inbox receives exactly one turn-ended notice with the expected wording, and the
///    helper receives zero `"Outbox outcomes: ..."` entries and runs zero further turns.
/// 2. The helper then sends one ordinary direct message (`notify_sender = 1`) and advances the
///    injected clock: the helper DOES receive its `"Outbox outcomes: 1 accepted."` entry, proving
///    ordinary outcome delivery stays active while silent helper notices stay quiet.
#[tokio::test]
async fn helper_turn_end_notifies_parent_once_without_waking_helper_while_ordinary_writes_keep_outcomes()
 {
    let mut stack = V10Stack::start_live_with_real_recipients().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;

    let parent = create_live_session(&stack, "019f0000-0000-7000-8000-00000000e101").await;
    let helper =
        create_delegate_helper(&stack, &parent, "019f0000-0000-7000-8000-00000000e102").await;
    let helper_id = String::from(helper.session_id.clone());

    prompt(
        &stack,
        &helper,
        "019f0000-0000-7000-8000-00000000e103",
        "complete step one",
    )
    .await;

    // Step across 10 full minute marks on the single injected ManualClock.
    let _ = step_minute_marks(&mut stack, 10).await;

    let parent_inbox = read_direct_inbox_bodies(&stack, &parent).await;
    let expected_notice = format!(
        "Router notice: your helper (session {helper_id}) finished its turn. \
         Read what it said with session_read_page, or send it the next prompt."
    );
    assert_eq!(
        parent_inbox,
        vec![expected_notice],
        "parent must receive exactly one helper turn-ended notice across 10 minute marks"
    );

    let helper_prompts_after_silent =
        prompts_sent_to_session(stack.live_agent_receipt(), &helper_id);
    assert_eq!(
        helper_prompts_after_silent.len(),
        1,
        "helper must not receive Outbox outcomes or run any extra turn after silent notice: \
         {helper_prompts_after_silent:?}"
    );
    assert!(
        helper_prompts_after_silent
            .iter()
            .all(|text| !text.contains("Outbox outcomes:")),
        "silent notice must never inject Outbox outcomes into helper: {helper_prompts_after_silent:?}"
    );

    // Control check: an ordinary direct message from the helper still gets its outcome entry.
    let front = stack.runtime().message_front().expect("message front");
    let admitted_helper =
        AdmittedLocalSession::admitted_by_local_session_directory(message_address(&stack, &helper));
    let _ = front
        .submit(
            &admitted_helper,
            DirectMessageWrite {
                request_id: RequestId::try_from("019f0000-0000-7000-8000-00000000e104".to_owned())
                    .expect("request id"),
                to: message_address(&stack, &parent),
                body: PostText::try_from("ordinary status update".to_owned()).expect("body"),
            },
        )
        .await
        .expect("ordinary helper direct message accepted");

    let _ = step_minute_marks(&mut stack, 3).await;

    let helper_prompts_after_ordinary =
        prompts_sent_to_session(stack.live_agent_receipt(), &helper_id);
    assert!(
        helper_prompts_after_ordinary
            .iter()
            .any(|text| text.contains("Outbox outcomes: 1 accepted.")),
        "ordinary direct message from helper must still produce an Outbox outcomes entry: \
         {helper_prompts_after_ordinary:?}"
    );

    stack.stop().await;
}

/// Restart (`DESIGN-2.md` §10):
/// An open helper turn left in `session-log.sqlite` when the Host stops is repaired on the next
/// start and sends one `"was cut off because the Router stopped"` notice to the parent; a second
/// restart sends no duplicate.
#[tokio::test]
async fn restart_closes_open_helper_turn_once_and_second_restart_sends_no_duplicate() {
    let mut stack = V10Stack::start_live_with_real_recipients().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;

    let parent = create_live_session(&stack, "019f0000-0000-7000-8000-00000000e201").await;
    let helper =
        create_delegate_helper(&stack, &parent, "019f0000-0000-7000-8000-00000000e202").await;
    let helper_id = String::from(helper.session_id.clone());

    // Stop the Host cleanly, then commit an unclosed TurnStarted into session-log.sqlite so the
    // next startup's `repair_open_work` must close it as interrupted by Router restart.
    stack.stop().await;
    {
        let clock: Arc<dyn router_clock::RuntimeClock> = stack.clock.clone();
        let (writer, task) = SessionLogWriter::open(
            &stack.collaboration_directory().join(SESSION_LOG_FILE_NAME),
            clock,
            RecordingBudget::default(),
        )
        .await
        .expect("reopen session log");
        let stop = CancellationToken::new();
        let running = tokio::spawn(task.run(stop.clone()));
        let key = SessionLogKey::for_hub_session(
            &String::from(helper.endpoint.service_id.clone()),
            &String::from(helper.endpoint.endpoint_id.clone()),
            &helper_id,
        );
        writer
            .commit_events(
                key,
                None,
                vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                    turn_id: "turn-open-before-restart".parse().expect("turn id"),
                })],
            )
            .await
            .expect("commit open turn");
        stop.cancel();
        running.await.expect("session log writer stops");
        drop(writer);
    }

    // First restart: startup repair closes the open turn and notifies the parent once.
    stack.start_runtime().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let expected_notice = format!(
        "Router notice: your helper (session {helper_id}) was cut off because the Router stopped. \
         Read what it said with session_read_page, or send it the next prompt."
    );
    let inbox_after_first_restart = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_first_restart,
        vec![expected_notice.clone()],
        "first restart must deliver exactly one cut-off notice to the parent"
    );

    // Second restart: no open turn remains, so no duplicate notice is sent.
    stack.restart().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let inbox_after_second_restart = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_second_restart,
        vec![expected_notice],
        "second restart must not send a second notice"
    );

    stack.stop().await;
}

/// Waits on the session log (with zero wall-clock sleeps) until `helper` has an open turn
/// recorded in `session_turns` and the hub has notified `HelperTurnNotifier`.
async fn wait_for_open_helper_turn(stack: &V10Stack, helper: &HubSessionRef) -> (String, String) {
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
            // Let the post-save observer enqueue `TurnStarted` onto `HelperTurnNotifier`.
            yield_rounds().await;
            let history_id: String = row.get(0);
            let turn_id: String = row.get(1);
            return (history_id, turn_id);
        }
        tokio::task::yield_now().await;
    }
}

/// Clean stop during an active helper turn (`CHANGE-1.md` §1):
/// A helper is in the middle of a held turn when the Host performs a clean stop. The notifier
/// writes one `"was cut off because the Router stopped"` notice to the outbox on disk before
/// `message_system.close()`. On restart, the parent receives exactly one notice; a second start
/// adds none.
#[tokio::test]
async fn clean_stop_during_open_helper_turn_notifies_parent_once_after_restart_and_second_start_adds_none()
 {
    let mut stack = V10Stack::start_live_with_real_recipients().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;

    let parent = create_live_session(&stack, "019f0000-0000-7000-8000-00000000e301").await;
    let helper =
        create_delegate_helper(&stack, &parent, "019f0000-0000-7000-8000-00000000e302").await;
    let helper_id = String::from(helper.session_id.clone());

    submit_prompt(
        &stack.supervisor(),
        stack.owner(),
        &helper,
        "019f0000-0000-7000-8000-00000000e303",
        "hold",
    )
    .await;
    let (_history_id, _turn_id) = wait_for_open_helper_turn(&stack, &helper).await;

    // Clean stop while the helper's turn is open.
    stack.stop().await;

    // First start after the clean stop: the outbox flushes the saved cut-off notice once.
    stack.start_runtime().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let expected_notice = format!(
        "Router notice: your helper (session {helper_id}) was cut off because the Router stopped. \
         Read what it said with session_read_page, or send it the next prompt."
    );
    let inbox_after_first = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_first,
        vec![expected_notice.clone()],
        "parent must receive exactly one cut-off notice after a clean stop during an open turn"
    );

    // Second start adds no duplicate notice.
    stack.restart().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let inbox_after_second = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_second,
        vec![expected_notice],
        "second start after clean stop must add no duplicate notice"
    );

    stack.stop().await;
}

/// Clean stop + unsaved end repaired at startup (`CHANGE-1.md` §1):
/// Clean stop writes the cut-off notice to the outbox stamped with the turn's start time. Even
/// if the turn's end is not saved so startup repair also finds that turn open and feeds it back
/// to the notifier, both derive the exact same deterministic request id and the parent receives
/// still exactly one notice.
#[tokio::test]
async fn clean_stop_with_unsaved_end_and_startup_repair_still_sends_exactly_one_notice() {
    let mut stack = V10Stack::start_live_with_real_recipients().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;

    let parent = create_live_session(&stack, "019f0000-0000-7000-8000-00000000e401").await;
    let helper =
        create_delegate_helper(&stack, &parent, "019f0000-0000-7000-8000-00000000e402").await;
    let helper_id = String::from(helper.session_id.clone());

    submit_prompt(
        &stack.supervisor(),
        stack.owner(),
        &helper,
        "019f0000-0000-7000-8000-00000000e403",
        "hold",
    )
    .await;
    let (history_id, turn_id) = wait_for_open_helper_turn(&stack, &helper).await;

    // Clean stop writes the cut-off notice into the outbox on disk with `started_at_ms`.
    stack.stop().await;

    // Simulate that the turn's end was not saved before exit: re-open `session_turns` while
    // keeping the original `started_event_id`, so startup repair finds the same turn open and
    // derives the exact same `started_at_ms` request id.
    {
        let db_path = stack.collaboration_directory().join(SESSION_LOG_FILE_NAME);
        let mut conn =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db_path))
                .await
                .expect("open session log for unsaved-end setup");
        let updated = sqlx::query(
            "UPDATE session_turns SET turn_state = 'open', closed_event_id = NULL \
             WHERE history_id = ? AND turn_id = ?",
        )
        .bind(&history_id)
        .bind(&turn_id)
        .execute(&mut conn)
        .await
        .expect("reopen turn row")
        .rows_affected();
        assert_eq!(updated, 1, "expected helper turn row to reopen");
        conn.close().await.expect("close log");
    }

    // Next start: `repair_open_work` closes the same turn and feeds `RestartInterrupted` with
    // `started_at_ms`; its request id collides cleanly with the clean-stop outbox row.
    stack.start_runtime().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let expected_notice = format!(
        "Router notice: your helper (session {helper_id}) was cut off because the Router stopped. \
         Read what it said with session_read_page, or send it the next prompt."
    );
    let inbox = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox,
        vec![expected_notice],
        "clean stop plus startup repair for the same turn must deliver still exactly one notice"
    );

    stack.stop().await;
}
