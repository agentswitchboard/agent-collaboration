//! Joined Host tests for T-0286 ("a Lead is told when its helper's turn ends") on one injected
//! `ManualClock`, real Tokio Central, real `CombinedRecipientSessionDirectory`, and real
//! `HostPushDelivery` (`DESIGN-2.md` §10).

#[path = "helper_turn_ended_notices_observe.rs"]
mod observe;
#[path = "helper_own_turn_notice.rs"]
mod own_turn;
#[path = "helper_turn_ended_notices_support.rs"]
mod support;

use std::sync::Arc;

use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MessageUnitPort, PostText, RequestId,
};
use switchboard_session_events::{RecordingBudget, SESSION_LOG_FILE_NAME, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};
use tokio_util::sync::CancellationToken;

use super::live_session::{prompt, submit_prompt};
use observe::{
    call_served_observe_as_parent, cut_off_notice, finished_notice, parent_session_authorization,
    parse_cut_off_notice_target, parse_notice_observe_call,
};
use support::{
    assert_stack_alive, load_session, message_address, prompts_sent_to_session,
    read_direct_inbox_bodies, restart_and_inspect, start_runtime_and_inspect,
    start_stack_with_parent_and_helper, step_mark_expecting_flush, step_minute_marks,
    trigger_next_handover_mark, wait_for_direct_inbox_nonempty, wait_for_open_helper_turn,
};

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
    let (mut stack, parent, helper, helper_id) = start_stack_with_parent_and_helper(
        "019f0000-0000-7000-8000-00000000e101",
        "019f0000-0000-7000-8000-00000000e102",
    )
    .await;

    prompt(
        &stack,
        &helper,
        "019f0000-0000-7000-8000-00000000e103",
        "complete step one",
    )
    .await;

    // Step across 10 full minute marks on the single injected ManualClock.
    step_mark_expecting_flush(&mut stack).await;
    let _ = step_minute_marks(&mut stack, 9).await;

    let parent_inbox = wait_for_direct_inbox_nonempty(&stack, &parent).await;
    let expected_notice = finished_notice(&helper);
    assert_eq!(
        parent_inbox,
        vec![expected_notice],
        "parent must receive exactly one helper turn-ended notice across 10 minute marks"
    );

    // Call the served MCP tool named in the notice with the exact `target` JSON parsed from the
    // notice, authenticated as the parent session, and verify it reads the helper's words.
    let (tool_name, observe_target) = parse_notice_observe_call(&parent_inbox[0]);
    assert_eq!(tool_name, "events_observe");
    let parent_auth = parent_session_authorization(stack.live_agent_receipt(), &parent);
    let observed =
        call_served_observe_as_parent(&stack, tool_name, observe_target, &parent_auth).await;
    let structured = &observed["result"]["structuredContent"];
    assert_eq!(
        structured["attached"], true,
        "parent session must attach to helper via notice target: {observed}"
    );
    let events_serialized = structured["events"].to_string();
    assert!(
        events_serialized.contains("before") && events_serialized.contains("after"),
        "events_observe with the notice's exact target must return the helper's words: {observed}"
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

    step_mark_expecting_flush(&mut stack).await;
    // Trigger the next HandoverRunner mark once and hold the manual clock at that mark while the
    // external `behavior-agent.ts` process records `"Outbox outcomes: 1 accepted."` so advancing
    // another mark can never expire `visit_outcome_sender`'s deadline and drop the outcome.
    trigger_next_handover_mark(&mut stack).await;
    let helper_prompts_after_ordinary = loop {
        assert_stack_alive(&stack, "waiting for ordinary Outbox outcomes delivery");
        if let Some(mac) = stack.mac.as_mut() {
            while let Ok(event) = mac.events.try_recv() {
                if let switchboard_message_custody::custody_task::CustodyTaskEvent::Failed(error) =
                    event
                {
                    panic!("custody task failed while waiting for Outbox outcomes: {error:?}");
                }
            }
        }
        stack.runtime().until_session_log_idle_for_test().await;
        let prompts = prompts_sent_to_session(stack.live_agent_receipt(), &helper_id);
        if prompts
            .iter()
            .any(|text| text.contains("Outbox outcomes: 1 accepted."))
        {
            break prompts;
        }
        tokio::task::yield_now().await;
    };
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
    let (mut stack, parent, helper, helper_id) = start_stack_with_parent_and_helper(
        "019f0000-0000-7000-8000-00000000e201",
        "019f0000-0000-7000-8000-00000000e202",
    )
    .await;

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
        writer
            .run_startup_recovery()
            .await
            .expect("recover session log before seeding open turn");
        let stop = CancellationToken::new();
        let running = tokio::spawn(task.run(stop.clone()));
        let key = SessionLogKey::for_hub_session(
            &String::from(helper.endpoint.service_id.clone()),
            &String::from(helper.endpoint.endpoint_id.clone()),
            &helper_id,
        );
        // No turn was sent before shutdown. Its first event can also be the
        // first time the SDK session appears in the durable log.
        writer
            .commit_events(
                key.clone(),
                Some(SessionLogSessionInput {
                    session_key: key,
                    agent_kind: Some(String::from(helper.endpoint.endpoint_id.clone())),
                    agent_session_id: Some(helper_id),
                }),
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
    start_runtime_and_inspect(&mut stack).await;
    step_mark_expecting_flush(&mut stack).await;
    hand_over_after_restart(&mut stack, &parent).await;

    let expected_notice = cut_off_notice(&helper);
    let inbox_after_first_restart = wait_for_direct_inbox_nonempty(&stack, &parent).await;
    assert_eq!(
        inbox_after_first_restart,
        vec![expected_notice.clone()],
        "first restart must deliver exactly one cut-off notice to the parent"
    );

    // Second restart: no open turn remains, so no duplicate notice is sent.
    restart_and_inspect(&mut stack).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let inbox_after_second_restart = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_second_restart,
        vec![expected_notice],
        "second restart must not send a second notice"
    );

    stack.stop().await;
}

/// Clean stop during an active helper turn (`CHANGE-1.md` §1):
/// A helper is in the middle of a held turn when the Host performs a clean stop. The notifier
/// writes one `"was cut off because the Router stopped"` notice to the outbox on disk before
/// `message_system.close()`. On restart, the parent receives exactly one notice; a second start
/// adds none.
#[tokio::test]
async fn clean_stop_during_open_helper_turn_notifies_parent_once_after_restart_and_second_start_adds_none()
 {
    let (mut stack, parent, helper, _helper_id) = start_stack_with_parent_and_helper(
        "019f0000-0000-7000-8000-00000000e301",
        "019f0000-0000-7000-8000-00000000e302",
    )
    .await;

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
    start_runtime_and_inspect(&mut stack).await;
    step_mark_expecting_flush(&mut stack).await;
    hand_over_after_restart(&mut stack, &parent).await;

    let expected_notice = cut_off_notice(&helper);
    assert!(
        !expected_notice.contains("events_observe"),
        "cut-off notice after restart must not name events_observe: {expected_notice}"
    );
    let inbox_after_first = wait_for_direct_inbox_nonempty(&stack, &parent).await;
    assert_eq!(
        inbox_after_first,
        vec![expected_notice.clone()],
        "parent must receive exactly one cut-off notice after a clean stop during an open turn"
    );

    // Second start adds no duplicate notice.
    restart_and_inspect(&mut stack).await;
    let _ = step_minute_marks(&mut stack, 3).await;

    let inbox_after_second = read_direct_inbox_bodies(&stack, &parent).await;
    assert_eq!(
        inbox_after_second,
        vec![expected_notice.clone()],
        "second start after clean stop must add no duplicate notice"
    );

    // Confirm Finding 1 live after restart: `events_observe` on the restarted helper before a new
    // prompt returns no helper words (empty in-memory hub history), which is why the cut-off
    // notice does not name it.
    load_session(&stack, &parent, "019f0000-0000-7000-8000-00000000e304").await;
    let parent_auth = parent_session_authorization(stack.live_agent_receipt(), &parent);
    let helper_target = serde_json::to_value(&helper).expect("helper target JSON");
    let after_restart_observed =
        call_served_observe_as_parent(&stack, "events_observe", helper_target, &parent_auth).await;
    assert_eq!(
        after_restart_observed["result"]["structuredContent"]["attached"], true,
        "parent can attach to restarted helper: {after_restart_observed}"
    );
    assert!(
        !after_restart_observed["result"]["structuredContent"]["events"]
            .to_string()
            .contains("before"),
        "events_observe after restart must not have pre-restart helper words: \
         {after_restart_observed}"
    );

    // Verify what the cut-off notice says ("To go on, load it if it is not loaded, and send it
    // the next prompt, target <JSON>."): take the exact target out of the message, load the
    // helper with it, send the next prompt with it, and confirm the helper completes a turn and
    // produces a live finished notice whose `events_observe` target now returns its words.
    let target_from_notice = parse_cut_off_notice_target(&inbox_after_second[0]);
    load_session(
        &stack,
        &target_from_notice,
        "019f0000-0000-7000-8000-00000000e305",
    )
    .await;
    prompt(
        &stack,
        &target_from_notice,
        "019f0000-0000-7000-8000-00000000e306",
        "continue after restart",
    )
    .await;
    step_mark_expecting_flush(&mut stack).await;
    let _ = step_minute_marks(&mut stack, 1).await;

    let inbox_after_continue = read_direct_inbox_bodies(&stack, &parent).await;
    let expected_finished = finished_notice(&helper);
    assert_eq!(
        inbox_after_continue,
        vec![expected_finished, expected_notice],
        "sending the next prompt after restart must finish and notify parent with events_observe"
    );
    let (tool_name, observe_target) = parse_notice_observe_call(&inbox_after_continue[0]);
    assert_eq!(tool_name, "events_observe");
    let observed_after_continue =
        call_served_observe_as_parent(&stack, tool_name, observe_target, &parent_auth).await;
    let events_serialized =
        observed_after_continue["result"]["structuredContent"]["events"].to_string();
    assert!(
        events_serialized.contains("before") && events_serialized.contains("after"),
        "events_observe on the post-restart finished turn must return the helper's words: \
         {observed_after_continue}"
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
    let (mut stack, parent, helper, _helper_id) = start_stack_with_parent_and_helper(
        "019f0000-0000-7000-8000-00000000e401",
        "019f0000-0000-7000-8000-00000000e402",
    )
    .await;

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
    start_runtime_and_inspect(&mut stack).await;
    step_mark_expecting_flush(&mut stack).await;
    hand_over_after_restart(&mut stack, &parent).await;

    let expected_notice = cut_off_notice(&helper);
    let inbox = wait_for_direct_inbox_nonempty(&stack, &parent).await;
    assert_eq!(
        inbox,
        vec![expected_notice],
        "clean stop plus startup repair for the same turn must deliver still exactly one notice"
    );

    stack.stop().await;
}

// Central can answer the send before its offer reaches this Mac. Keep time
// at the flush until the offer lands, without marking the notice seen.
// Then hold the first handover mark until the parent has answered.
async fn hand_over_after_restart(
    stack: &mut super::stack::V10Stack,
    parent: &collaboration_protocol::SessionRef,
) {
    use switchboard_machine_core_store::{InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore};

    let address = message_address(stack, parent);
    let mut inbox = InboxStore::new(
        MachineLocalStore::open(&stack.work_directory().join(MACHINE_LOCAL_DATABASE))
            .await
            .expect("open the fixture inbox"),
    );
    loop {
        assert_stack_alive(stack, "waiting for the local notice");
        let rows = inbox.scan_direct_handoffs().await.expect("read handoffs");
        assert!(rows.corrupt_rows.is_empty());
        if rows.healthy.iter().any(|row| row.target == address) {
            break;
        }
        tokio::task::yield_now().await;
    }
    drop(inbox);
    trigger_next_handover_mark(stack).await;
    let supervisor = stack.supervisor();
    let mut snapshots = loop {
        assert_stack_alive(stack, "waiting for the restarted parent's load");
        if let Some((_, snapshots, _)) = supervisor
            .session_snapshots_for_id(parent.session_id.clone())
            .find(|(target, _, _)| target == parent)
        {
            break snapshots;
        }
        tokio::task::yield_now().await;
    };
    snapshots
        .wait_for(|state| state.last_live_turn.is_some())
        .await
        .expect("parent stopped before completing the notice turn");
    let _ = step_minute_marks(stack, 1).await;
    let parent_id = String::from(parent.session_id.clone());
    assert_eq!(
        prompts_sent_to_session(stack.live_agent_receipt(), &parent_id).len(),
        1,
        "the restarted parent must get exactly one notice prompt without a manual load"
    );
}
