//! Prompts an earlier Router run left waiting (D35, decision 8; R66, R71, B1): each is in the
//! log as the command owner's queue save writes it, its receipt and its kept authority, and
//! nothing of it is in this run's memory. The composed owner runs the first when asked to
//! dispatch, through the real adapter and supervisor, and the turn-end watch runs the next
//! once the agent ends that turn. Each user message is saved once, at the place the hub gave
//! it, and the hub's typed view holds it once under the Router's item id.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A rig that cannot save its waiting prompts, or a missing message, fails its test."
)]

use switchboard_session_command_service::sha256_hex;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, QueuedAuthority,
    ReceiptAction, SessionLogEventPayload, WaitingState,
};
use workspace_ids::{PersonId, RequestId};

use super::rig::{FixtureAgent, Rig, RigSession, user_sender, user_text};

/// The local owner's person id, as the earlier run admitted the prompts under.
const OWNER_PERSON: &str = "01a22cde-9655-7901-9dfd-3bd58f3b1001";
const FIRST: &str = "first waiting prompt";
const SECOND: &str = "second waiting prompt";

/// Saves one waiting prompt exactly as `queue_or_start` saves it for the local owner: the
/// receipt, its FIFO place, and the authority it was admitted under, in one forced save.
async fn keep_waiting(rig: &Rig, session: &RigSession, words: &str) -> RequestId {
    let request_id = rig.new_request_id();
    let person: PersonId = OWNER_PERSON.parse().expect("person");
    let queue_order = rig
        .writer
        .next_queue_order(&session.key)
        .await
        .expect("queue order");
    let receipt = CommandReceipt {
        sender: person.clone(),
        content_sha256: sha256_hex(words.as_bytes()),
        action: ReceiptAction::Prompt {
            prompt: AdmittedPrompt {
                verb: PromptVerb::Queue,
                model: None,
                mode: None,
                parts: vec![AdmittedPart::Text {
                    text: words.to_owned(),
                }],
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: rig.now_ms() + 3_600_000,
            },
        },
    };
    let queued = rig.writer.new_command_event(
        request_id.as_str(),
        SessionLogEventPayload::Command {
            command: CommandEvent::Queued {
                waiting_reason: None,
                receipt,
                queue_order,
                state: WaitingState::Queued,
                authority: QueuedAuthority {
                    person_id: person,
                    ticket: None,
                    workspaces: Vec::new(),
                },
            },
        },
    );
    rig.writer
        .commit_events(session.key.clone(), None, vec![queued])
        .await
        .expect("the waiting prompt is saved");
    request_id
}

/// Oracle: R66 "a waiting prompt runs when the turn before it ends", D35 and decision 8 (a
/// prompt queued in an earlier run runs under its kept authority), R71 and B1 (the user
/// message is saved once at the place the hub gave it). Through the composed Host: the agent
/// reads each prompt once, in FIFO order, the second only after the first turn ended.
async fn waiting_prompts_run_in_order(agent: FixtureAgent) {
    // Arrange: two prompts waiting in the log, none in memory.
    let rig = Rig::start(agent, 1, |_| {}).await;
    let session = rig.session(1);
    let first = keep_waiting(&rig, &session, FIRST).await;
    let second = keep_waiting(&rig, &session, SECOND).await;

    // Act: the owner runs the first; the fixture holds its turn.
    rig.service.dispatch_waiting(&session.key).await;
    rig.until_agent_read("session/prompt", 1).await;
    let waiting_while_running = rig.waiting(&session).await;
    let first_logged = rig.logged_user_items(&session, &first).await;
    let typed_while_running = rig.typed_user_items(&session).await;
    let prompted_while_running = rig.prompted_texts();
    // Act: the agent ends the first turn; the turn-end watch runs the second.
    rig.release("release");
    rig.until_agent_read("session/prompt", 2).await;
    let second_logged = rig.until_user_item_logged(&session, &second).await;
    rig.until_owner_idle(&session).await;
    let typed_after = rig.typed_user_items(&session).await;
    let waiting_after = rig.waiting(&session).await;
    let prompted = rig.prompted_texts();
    let steers = rig.agent_read("_session/steering", None);
    let cancels = rig.agent_read("session/cancel", None);
    rig.shutdown().await;

    // Assert: only the first ran while its turn was held; the second waited.
    assert_eq!(prompted_while_running, [FIRST], "{agent:?}");
    let still_waiting: Vec<_> = waiting_while_running
        .iter()
        .map(|entry| entry.request_id.clone())
        .collect();
    assert_eq!(still_waiting, std::slice::from_ref(&second), "{agent:?}");
    // Assert: one user message per prompt, saved at the hub's place under the Router's id.
    let [first_item] = first_logged.as_slice() else {
        panic!("one saved user message for the first prompt: {first_logged:?}");
    };
    assert_eq!(user_text(first_item), Some(FIRST));
    assert_eq!(user_sender(first_item), Some(OWNER_PERSON));
    let [typed_first] = typed_while_running.as_slice() else {
        panic!("one user message in the hub's typed view: {typed_while_running:?}");
    };
    assert_eq!(
        (&typed_first.id, typed_first.order),
        (&first_item.id, first_item.order),
        "the log saved the message where the hub placed it"
    );
    let [second_item] = second_logged.as_slice() else {
        panic!("one saved user message for the second prompt: {second_logged:?}");
    };
    assert_ne!(
        second_item.turn, first_item.turn,
        "the second prompt ran as its own turn"
    );
    let typed_ids: Vec<_> = typed_after
        .iter()
        .map(|item| (item.id.clone(), item.order))
        .collect();
    assert_eq!(
        typed_ids,
        [
            (first_item.id.clone(), first_item.order),
            (second_item.id.clone(), second_item.order)
        ],
        "each prompt's message once, at its place, in order"
    );
    // Assert: each prompt reached the agent once, as a prompt, and nothing was cancelled.
    assert_eq!(prompted, [FIRST, SECOND], "{agent:?}");
    assert!(waiting_after.is_empty(), "{waiting_after:?}");
    assert_eq!((steers, cancels), (0, 0), "{agent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_steering_agent() {
    waiting_prompts_run_in_order(FixtureAgent::Steering).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_agent_that_cannot_steer() {
    waiting_prompts_run_in_order(FixtureAgent::NoSteering).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_concurrent_prompt_agent() {
    waiting_prompts_run_in_order(FixtureAgent::Antigravity).await;
}

/// Hold the command owner's admission after the durable claim. A separate
/// supervisor prompt takes the idle turn before the queued one can reserve it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_competing_turn_after_claim_leaves_the_prompt_first_in_line() {
    use collaboration_contracts::ProviderConversationBackend as _;
    use collaboration_protocol::{
        ConversationPromptRequest, MessageDelivery, OperationId, ProviderIdentity,
    };
    use switchboard_harness_controller::external_provider_supervisor::AdmissionTestPause;
    use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode};
    use tokio::sync::oneshot;

    use tokio::io::AsyncWriteExt;
    let rig = Rig::start(FixtureAgent::HeldQueue, 1, |_| {}).await;
    let signal = tokio::net::UnixListener::bind(rig.output_signal_path()).expect("output barrier");
    let mut held;
    let session = rig.session(1);
    let first = keep_waiting(&rig, &session, FIRST).await;
    let second = keep_waiting(&rig, &session, SECOND).await;
    let mut expected = rig.waiting(&session).await;
    let (entered, at_reservation) = oneshot::channel();
    let (proceed, release) = oneshot::channel();
    *rig.supervisor
        .test_state()
        .admission_before_reservation_test_pause
        .lock()
        .expect("admission pause") = Some(AdmissionTestPause { entered, release });

    {
        let dispatch = rig.service.dispatch_waiting(&session.key);
        tokio::pin!(dispatch);
        tokio::select! {
            reached = at_reservation => reached.expect("admission reached"),
            () = &mut dispatch => panic!("dispatch ended before admission"),
        }
        let receipt = rig
            .writer
            .receipt(&session.key, first.as_str())
            .await
            .expect("read")
            .expect("claim");
        assert_eq!(receipt.state, CommandReceiptState::Claimed);
        let owner = ProviderIdentity::try_human("mac-owner".to_owned()).expect("local owner");
        rig.supervisor
            .prompt(ConversationPromptRequest {
                operation_id: OperationId::generate(),
                input_id: None,
                target: session.target.clone(),
                generation: None,
                requested_by: owner.clone(),
                approver: owner,
                prompt: serde_json::from_value(
                    serde_json::json!({"kind":"humanUser","text":"competing turn"}),
                )
                .expect("prompt"),
                delivery: MessageDelivery::Auto,
            })
            .await
            .expect("competing prompt admitted");
        (held, _) = signal.accept().await.expect("competing turn held");
        proceed.send(()).expect("release admission");
        dispatch.await;
    }

    expected.first_mut().expect("first").version += 1;
    assert_eq!(rig.waiting(&session).await, expected);
    assert_eq!(rig.held_prompted_texts(), ["competing turn"]);
    let events = rig
        .writer
        .request_events(&session.key, first.as_str())
        .await
        .expect("events");
    assert!(matches!(
        events.last().map(|event| &event.record.payload),
        Some(SessionLogEventPayload::Command {
            command: CommandEvent::HandedBack {
                queue_order: 1,
                entry_version: 2,
                reason: CommandRefusalCode::TurnRunning
            }
        })
    ));
    held.write_all(b"output").await.expect("end competing turn");
    let logged = rig.until_user_item_logged(&session, &second).await;
    assert_eq!(logged.len(), 1);
    assert_eq!(rig.logged_user_items(&session, &first).await.len(), 1);
    rig.until_owner_idle(&session).await;
    assert_eq!(rig.held_prompted_texts(), ["competing turn", FIRST, SECOND]);
    assert!(rig.waiting(&session).await.is_empty());
    rig.shutdown().await;
}

/// Oracle: D41 and D47. The log falls behind between the claim and the session owner's own
/// look, and the hand-back's save is what makes it current again. No other save, command or
/// turn end follows, so nothing else would wake the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_that_recovers_with_the_hand_back_starts_the_prompt_by_itself() {
    use switchboard_harness_controller::external_provider_supervisor::AdmissionTestPause;
    use switchboard_session_payloads::CommandRefusalCode;
    use tokio::sync::oneshot;

    let rig = Rig::start(FixtureAgent::NoSteering, 1, |_| {}).await;
    let session = rig.session(1);
    let first = keep_waiting(&rig, &session, FIRST).await;
    let second = keep_waiting(&rig, &session, SECOND).await;
    let (entered, at_reservation) = oneshot::channel();
    let (proceed, release) = oneshot::channel();
    *rig.supervisor
        .test_state()
        .admission_before_reservation_test_pause
        .lock()
        .expect("admission pause") = Some(AdmissionTestPause { entered, release });

    {
        let dispatch = rig.service.dispatch_waiting(&session.key);
        tokio::pin!(dispatch);
        tokio::select! {
            reached = at_reservation => reached.expect("admission reached"),
            () = &mut dispatch => panic!("dispatch ended before admission"),
        }
        let mut holder = rig.second_connection("session-log.sqlite").await;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut holder)
            .await
            .expect("hold the log");
        let title = rig.writer.new_event(SessionLogEventPayload::TitleChanged {
            title: "not saved".to_owned(),
        });
        rig.writer
            .commit_events(session.key.clone(), None, vec![title])
            .await
            .expect_err("the log is held");
        sqlx::Connection::close(holder).await.expect("let go");
        assert!(rig.writer.recording_health(&session.key).is_behind());
        proceed.send(()).expect("release admission");
        dispatch.await;
    }

    let waiting: Vec<_> = rig
        .waiting(&session)
        .await
        .into_iter()
        .map(|entry| entry.request_id)
        .collect();
    assert_eq!(
        waiting,
        std::slice::from_ref(&second),
        "the first one started"
    );
    let handed_back = rig
        .writer
        .request_events(&session.key, first.as_str())
        .await
        .expect("events")
        .into_iter()
        .filter(|event| {
            matches!(
                event.record.payload,
                SessionLogEventPayload::Command {
                    command: CommandEvent::HandedBack {
                        reason: CommandRefusalCode::RecordingBehind,
                        ..
                    }
                }
            )
        })
        .count();
    assert_eq!(handed_back, 1, "the owner refused it once for the late log");
    rig.until_agent_read("session/prompt", 1).await;
    rig.release("release");
    rig.until_agent_read("session/prompt", 2).await;
    rig.until_user_item_logged(&session, &second).await;
    assert_eq!(rig.prompted_texts(), [FIRST, SECOND]);
    rig.shutdown().await;
}

/// Oracle: D47 and D204. The adapter needs the session's record before it can hand a prompt
/// over. A failed read waits for recording. A missing session requires a person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_keeps_its_place_while_its_session_record_cannot_be_had() {
    use switchboard_session_calls::{CommandAction, CommandEnding};
    use switchboard_session_payloads::CommandRefusalCode;

    for (hide, show, reason) in [
        (
            "UPDATE provider_session_records SET requested_policy_json = '!' || requested_policy_json",
            "UPDATE provider_session_records SET requested_policy_json = substr(requested_policy_json, 2)",
            CommandRefusalCode::SessionStateChanged,
        ),
        (
            "UPDATE provider_session_records SET target_session_id = '!' || target_session_id",
            "UPDATE provider_session_records SET target_session_id = substr(target_session_id, 2)",
            CommandRefusalCode::HistoryNotRestored,
        ),
    ] {
        let rig = super::commands::start(FixtureAgent::NoSteering, 1).await;
        let session = rig.session(1);
        let first = keep_waiting(&rig, &session, FIRST).await;
        keep_waiting(&rig, &session, SECOND).await;
        let mut expected = rig.waiting(&session).await;
        rig.alter_file("operations.sqlite", hide).await;

        rig.service.dispatch_waiting(&session.key).await;

        if reason == CommandRefusalCode::HistoryNotRestored {
            for entry in &mut expected {
                entry.state = WaitingState::Paused;
                entry.hold_reason = Some(switchboard_session_payloads::WaitingReason::AgentGone);
                entry.version += 1;
            }
            expected.first_mut().expect("first").version += 1;
        }
        assert_eq!(rig.waiting(&session).await, expected, "{reason:?}");
        let events = rig
            .writer
            .request_events(&session.key, first.as_str())
            .await
            .expect("events");
        if reason == CommandRefusalCode::SessionStateChanged {
            assert_eq!(
                events.len(),
                1,
                "a recording delay must not claim: {events:?}"
            );
            let wait = switchboard_session_read_service::WaitingReasonPort::subscribe(
                &rig.service,
                &session.key,
            );
            assert_eq!(
                wait.borrow().as_ref().map(|w| w.reason),
                Some(switchboard_session_payloads::WaitingReason::RecordingBehind)
            );
        } else {
            assert!(
                events.iter().any(|event| matches!(
                    &event.record.payload,
                    SessionLogEventPayload::Command {
                        command: CommandEvent::HandedBack { reason: saved, .. }
                    } if *saved == reason
                )),
                "{reason:?}: {events:?}"
            );
        }
        assert!(rig.prompted_texts().is_empty());

        rig.alter_file("operations.sqlite", show).await;
        let owner = super::commands::local_owner(OWNER_PERSON.parse().expect("person"));
        if reason == CommandRefusalCode::SessionStateChanged {
            rig.service.dispatch_waiting(&session.key).await;
        } else {
            let (_, resumed) = rig.send(&owner, 1, CommandAction::ResumeQueue).await;
            assert!(matches!(resumed, CommandEnding::QueueChanged { .. }));
        }
        rig.until_agent_read("session/prompt", 1).await;
        rig.release("release");
        rig.until_agent_read("session/prompt", 2).await;
        assert_eq!(rig.prompted_texts(), [FIRST, SECOND]);
        rig.shutdown().await;
    }
}

/// A known close parks the queue. A read failure leaves the original entry runnable.
#[tokio::test]
async fn saved_close_and_record_read_failure_keep_distinct_queue_receipts() {
    use switchboard_session_payloads::CommandRefusalCode;

    for (change, reason) in [
        (
            "UPDATE provider_session_records SET requested_policy_json = '!' || requested_policy_json",
            CommandRefusalCode::SessionStateChanged,
        ),
        (
            "UPDATE provider_session_records SET target_session_id = '!' || target_session_id",
            CommandRefusalCode::HistoryNotRestored,
        ),
    ] {
        let rig = super::commands::start(FixtureAgent::HeldQueue, 1).await;
        let session = rig.session(1);
        let first = keep_waiting(&rig, &session, FIRST).await;
        let mut expected = rig.waiting(&session).await;
        rig.alter_file(
            "operations.sqlite",
            "UPDATE provider_session_records SET desired_state = 'closed', closed_at_ms = 1",
        )
        .await;
        rig.service.dispatch_waiting(&session.key).await;
        let entry = expected.first_mut().expect("first waiting entry");
        entry.state = WaitingState::Paused;
        entry.version = 2;
        entry.hold_reason = Some(switchboard_session_payloads::WaitingReason::SessionClosed);
        assert_eq!(rig.waiting(&session).await, expected);
        let events = rig
            .writer
            .request_events(&session.key, first.as_str())
            .await
            .expect("first receipt");
        assert_eq!(
            events.len(),
            1,
            "close must not claim the prompt: {events:?}"
        );
        rig.alter_file(
            "operations.sqlite",
            "UPDATE provider_session_records SET desired_state = 'open', closed_at_ms = NULL",
        )
        .await;
        // A reopen never releases the first entry. Exercise the failed record
        // read with a runnable neighbour and keep the first receipt intact.
        let second = keep_waiting(&rig, &session, SECOND).await;
        expected.push(
            rig.waiting(&session)
                .await
                .pop()
                .expect("second waiting entry"),
        );
        rig.alter_file("operations.sqlite", change).await;
        rig.service.dispatch_waiting(&session.key).await;
        let events = rig
            .writer
            .request_events(&session.key, second.as_str())
            .await
            .expect("events");
        if reason == CommandRefusalCode::SessionStateChanged {
            assert_eq!(
                events.len(),
                1,
                "a recording delay must not claim: {events:?}"
            );
            let wait = switchboard_session_read_service::WaitingReasonPort::subscribe(
                &rig.service,
                &session.key,
            );
            assert_eq!(
                wait.borrow().as_ref().map(|w| w.reason),
                Some(switchboard_session_payloads::WaitingReason::RecordingBehind)
            );
        } else {
            assert!(
                events.iter().any(|event| matches!(
                    &event.record.payload,
                    SessionLogEventPayload::Command {
                        command: CommandEvent::HandedBack { reason: saved, .. }
                    } if *saved == reason
                )),
                "missing {reason:?} hand-back: {events:?}"
            );
        }
        if reason == CommandRefusalCode::HistoryNotRestored {
            let entry = expected.last_mut().expect("second waiting entry");
            entry.version += 2;
            entry.state = WaitingState::Paused;
            entry.hold_reason = Some(switchboard_session_payloads::WaitingReason::AgentGone);
        }
        assert_eq!(rig.waiting(&session).await, expected);
        assert!(
            !rig.output_signal_path()
                .with_file_name("prompts.jsonl")
                .exists()
        );
        rig.shutdown().await;
    }
}
