//! Confirm that the writer, retry driver, and report agree on which session is waiting.
use super::*;
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, SESSION_LOG_FILE_NAME,
    SaveStatus,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
    registration_scope_test::StubRegistrationScopeLookup,
    save_book_file_test::observe_saves,
    session_log_input, session_log_key,
};
use message_board::SessionRef;
use session_event_model::{
    DraftItemBody, InputId, ItemCorrelation, ItemFamily, SessionEvent, SessionState, SkillView,
    SourceItemKey, TypedItemFact,
};
use std::num::NonZeroUsize;
use switchboard_session_payloads::{AssistantBody, BoundedText};
use uuid::Uuid;

fn fixed_id(index: u64) -> Uuid {
    Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + index,
        0,
    ))
}

fn session(index: u64) -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_id(0), "endpointId": "claude-local"},
        "sessionId": fixed_id(index),
    }))
    .unwrap()
}

async fn setup(
    hub: &Arc<ProviderSessionEventHub>,
    session: &SessionRef,
    incarnation: Uuid,
    stop: &CancellationToken,
) -> DurablePublisher {
    let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
    inbox.install_incarnation(None, incarnation).unwrap();
    tokio::spawn(worker.unwrap().run(stop.clone()));
    let publisher = DurablePublisher::for_hub_session(hub, session, inbox);
    let baseline = HubPublicationBaseline {
        state: SessionState::Idle,
        turn_running: false,
        active_turn_id: None,
        capabilities: None,
        settings: None,
        skills: SkillView::Unknown,
        history: HubHistoryAvailability::Available,
    };
    let stamp = HubPublicationStamp {
        incarnation,
        sequence: 1,
    };
    assert_eq!(
        publisher.publish_rebase(stamp, baseline).await,
        DurablePublicationOutcome::Shown
    );
    publisher
}

fn turn_start(session: &SessionRef) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnStarted {
        turn_id: session.session_id.as_str().to_owned(),
        input_id: InputId::new("input").unwrap(),
    })
}

async fn until(stage: &str, satisfied: impl Fn() -> bool) {
    for _ in 0..250_000 {
        if satisfied() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("scheduler limit reached at {stage}");
}

#[tokio::test(flavor = "current_thread")]
async fn writer_backlog_only_good_sessions_report_caught_up_and_their_records_are_present() {
    let root = tempfile::tempdir().unwrap();
    let clock = manual_clock();
    let (writer, task) = open(root.path(), clock.clone()).await;
    writer.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let hub = Arc::new(
        ProviderSessionEventHub::new(clock.clone(), Arc::new(StubRegistrationScopeLookup))
            .with_session_log(writer.clone()),
    );
    let sessions = [session(1), session(2), session(3)];
    let blocked = &sessions[1];
    let blocked_key = session_log_key(blocked);
    writer
        .ensure_session(&session_log_input(blocked))
        .await
        .unwrap();
    // The next assistant group can take the last signed place. Its first
    // message cannot fit, on the first attempt or any later attempt.
    let last_place = u64::try_from(i64::MAX).unwrap();
    let prefix = placed_item(&writer, last_place - 1);
    writer
        .store
        .lock()
        .await
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: blocked_key.clone(),
                events: vec![prefix.clone()],
            }],
            0,
        )
        .await
        .unwrap();
    assert_eq!(
        writer.next_item_place(&blocked_key).await.unwrap(),
        Some(last_place)
    );

    let path = root.path().join(SESSION_LOG_FILE_NAME);
    let (_capture, mut lines) = observe_saves(&path, sessions.clone()).await;
    let mut jobs = Vec::new();
    let mut saves = Vec::new();
    for (index, target) in sessions.iter().enumerate() {
        let incarnation = fixed_id(10 + u64::try_from(index).unwrap());
        let publisher = setup(&hub, target, incarnation, &stop).await;
        let mut facts = vec![turn_start(target)];
        if target == blocked {
            let correlation = ItemCorrelation {
                family: ItemFamily::AgentMessage,
                source_key: SourceItemKey::AgentNamed("blocked".to_owned()),
            };
            facts.push(HubPublicationFact::Item(TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("retry this item"),
                }),
            }));
            facts.push(HubPublicationFact::Item(TypedItemFact::Completed {
                correlation,
            }));
        }
        saves.push(publisher.saves());
        let stamp = HubPublicationStamp {
            incarnation,
            sequence: 2,
        };
        jobs.push(tokio::spawn(publisher.publish_commit(stamp, facts, 0)));
        until("writer submission", || {
            writer.queued_requests_for_test() == index + 1
        })
        .await;
    }

    clock.advance(Duration::from_secs(10)).unwrap();
    until("three late reports", || lines.len() >= 3).await;
    let mut late = std::collections::BTreeSet::new();
    for report in std::iter::from_fn(|| lines.try_recv().ok()) {
        assert_eq!(report.message, "session record fell behind");
        if report.session == blocked.session_id.as_str() {
            assert_eq!(report.rows.len(), 1);
            assert_eq!(report.rows[0].event_id, prefix.event_id);
        } else {
            assert!(report.rows.is_empty());
        }
        assert!(late.insert(report.session));
    }
    for (session, book) in sessions.iter().zip(&saves) {
        assert!(late.contains(session.session_id.as_str()));
        assert_eq!(
            book.status(),
            SaveStatus {
                unsaved: 1,
                lost: 0,
                oldest_unsaved_ms: 10_000,
                trouble: None,
            }
        );
    }
    let running = tokio::spawn(task.run(stop.clone()));
    let retry_at = clock.monotonic_now().after(Duration::from_millis(50));
    until("isolated retry and two confirmed turns", || {
        jobs[0].is_finished()
            && jobs[2].is_finished()
            && clock
                .active_waits()
                .iter()
                .any(|wait| wait.deadline == retry_at && wait.first_polled_at.is_some())
    })
    .await;
    let mut caught_up = std::collections::BTreeSet::new();
    for report in std::iter::from_fn(|| lines.try_recv().ok()) {
        assert_eq!(report.message, "session record caught up");
        assert_ne!(report.session, blocked.session_id.as_str());
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.rows[0].event_number, 1);
        assert_eq!(
            report.rows[0].record.payload,
            SessionLogEventPayload::TurnStarted {
                turn_id: report.session.parse().unwrap(),
            }
        );
        assert!(caught_up.insert(report.session));
    }
    for index in [0, 2] {
        assert!(caught_up.contains(sessions[index].session_id.as_str()));
        assert_eq!(saves[index].status(), SaveStatus::default());
    }
    assert!(!jobs[1].is_finished());
    assert_eq!(saves[1].status().unsaved, 1);
    assert_eq!(saves[1].status().lost, 0);
    saves[1].request_immediate_stop();
    for (index, job) in jobs.into_iter().enumerate() {
        let expected = if index == 1 {
            DurablePublicationOutcome::NotShown
        } else {
            DurablePublicationOutcome::Shown
        };
        assert_eq!(job.await.unwrap(), expected);
    }
    let lost = lines.try_recv().unwrap();
    assert_eq!(lost.message, "session record is incomplete");
    assert_eq!(lost.session, blocked.session_id.as_str());
    assert_eq!(lost.rows.len(), 1);
    assert_eq!(lost.rows[0].event_id, prefix.event_id);
    assert_eq!(saves[1].status().lost, 1);
    assert!(lines.try_recv().is_err());
    stop.cancel();
    running.await.unwrap();
}

/// Drive the production writer one request at a time so the interrupted session
/// cannot be hidden by another session's next successful force. Only the sent
/// copy of its item is made unrepresentable. The driver retains its original.
async fn force_retry(
    task: &mut SessionLogWriterTask,
    key: &SessionLogKey,
    blocked: bool,
    original: &mut Option<Vec<NewSessionLogEvent>>,
) {
    let mut request = task.requests.recv().await.unwrap();
    *task.writer.queue_count() -= 1;
    assert_eq!(request.session(), key);
    let WriterRequest::Events { events, .. } = &mut request else {
        panic!("expected a durable save");
    };
    let expected = original.get_or_insert_with(|| events.clone());
    assert_eq!(events, expected, "retry changed event ids or contents");
    if blocked {
        let SessionLogEventPayload::ItemFinished { item } = &mut events.last_mut().unwrap().payload
        else {
            panic!("the retry must include the whole answer");
        };
        item.order = switchboard_session_payloads::ItemOrder::from(u64::MAX);
    }
    task.force_group(vec![request]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn ten_minutes_of_one_bad_row_only_blocks_its_session_until_the_retry_saves() {
    let root = tempfile::tempdir().unwrap();
    let clock = manual_clock();
    let (writer, mut task) = open(root.path(), clock.clone()).await;
    writer.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let hub = Arc::new(
        ProviderSessionEventHub::new(clock.clone(), Arc::new(StubRegistrationScopeLookup))
            .with_session_log(writer.clone()),
    );
    let target = session(4);
    let others = [
        session_log_input(&session(5)),
        session_log_input(&session(6)),
    ];
    let path = root.path().join(SESSION_LOG_FILE_NAME);
    let (_capture, mut lines) = observe_saves(&path, [target.clone()]).await;
    let incarnation = fixed_id(19);
    let publisher = setup(&hub, &target, incarnation, &stop).await;
    let correlation = ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed("delayed".to_owned()),
    };
    let facts = vec![
        turn_start(&target),
        HubPublicationFact::Item(TypedItemFact::Drafted {
            correlation: correlation.clone(),
            body: DraftItemBody::Assistant(AssistantBody::Message {
                text: BoundedText::whole("save me exactly once"),
            }),
        }),
        HubPublicationFact::Item(TypedItemFact::Completed { correlation }),
    ];
    let stamp = HubPublicationStamp {
        incarnation,
        sequence: 2,
    };
    let job = tokio::spawn(publisher.publish_commit(stamp, facts, 0));
    let key = publisher.session_key();
    let mut original = None;
    let refusal = NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Damaged);
    for step in 0_u64..120 {
        force_retry(&mut task, key, true, &mut original).await;
        let delay = (50_u64 << step.min(7)).min(5_000);
        let due = clock.monotonic_now().after(Duration::from_millis(delay));
        until("retry pause", || {
            clock
                .active_waits()
                .iter()
                .any(|wait| wait.first_polled_at.is_some() && wait.deadline == due)
        })
        .await;
        assert!(!job.is_finished());
        assert_eq!(
            publisher.saves().status(),
            SaveStatus {
                unsaved: 1,
                lost: 0,
                oldest_unsaved_ms: step * 5_000,
                trouble: Some(RecordingBehindReason::Damaged),
            }
        );
        assert_eq!(publisher.admit_new_turn(), refusal);
        for other in &others {
            assert_eq!(
                writer.admit_new_turn(&other.session_key),
                NewTurnAdmission::Admitted,
                "another session was blocked by a bad row at step {step}"
            );
            let event = turn_started(&writer, &format!("good-{step}"));
            let receipt = writer
                .submit_events(
                    other.session_key.clone(),
                    Some(other.clone()),
                    vec![event.clone()],
                )
                .unwrap();
            let request = task.requests.recv().await.unwrap();
            *task.writer.queue_count() -= 1;
            assert_eq!(request.session(), &other.session_key);
            task.force_group(vec![request]).await;
            assert_eq!(
                receipt.await.unwrap().unwrap().durable_end(),
                Some(step + 1)
            );
            let cut = writer
                .durable_cut(&other.session_key, step)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(cut.events.len(), 1);
            assert_eq!(cut.events[0].event_id, event.event_id);
            assert_eq!(cut.events[0].record.payload, event.payload);
            assert_eq!(
                publisher.admit_new_turn(),
                refusal,
                "unrelated success cleared the cause"
            );
        }
        clock.advance(Duration::from_secs(5)).unwrap();
        assert_eq!(
            publisher.admit_new_turn(),
            refusal,
            "lost the cause before retry"
        );
    }
    assert_eq!(publisher.saves().status().oldest_unsaved_ms, 600_000);
    let late = lines.try_recv().unwrap();
    assert_eq!(late.message, "session record fell behind");
    assert!(late.rows.is_empty());
    assert!(lines.try_recv().is_err());
    force_retry(&mut task, key, false, &mut original).await;
    assert_eq!(job.await.unwrap(), DurablePublicationOutcome::Shown);
    assert_eq!(publisher.admit_new_turn(), NewTurnAdmission::Admitted);
    let recovered = lines.try_recv().unwrap();
    assert_eq!(recovered.message, "session record caught up");
    let expected = original.unwrap();
    assert_eq!(expected.len(), recovered.rows.len());
    for (event, row) in expected.iter().zip(&recovered.rows) {
        assert_eq!(row.event_id, event.event_id);
        assert_eq!(row.record.payload, event.payload);
    }
    assert!(lines.try_recv().is_err());
    assert!(writer.is_idle());
    stop.cancel();
}

#[tokio::test(flavor = "current_thread")]
async fn an_idle_writer_recovers_after_a_full_disk_refused_only_a_command_receipt() {
    recover_after_refused_receipt(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_full_disk_waits_for_the_last_reservation_to_leave_before_idle_recovery() {
    recover_after_refused_receipt(true).await;
}

async fn recover_after_refused_receipt(hold_other_session: bool) {
    use switchboard_session_log::{
        AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction,
    };

    let root = tempfile::tempdir().unwrap();
    let clock = manual_clock();
    let (writer, task) = SessionLogWriter::open(
        &root.path().join(SESSION_LOG_FILE_NAME),
        clock.clone(),
        RecordingBudget::default(),
    )
    .await
    .unwrap();
    writer.run_startup_recovery().await.unwrap();
    let session = session_input("only-command-receipt");
    let key = &session.session_key;
    writer.ensure_session(&session).await.unwrap();
    writer.cap_file_pages_for_test(1).await.unwrap();
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));

    let request = fixed_id(60).to_string();
    let receipt = writer.new_command_event(
        &request,
        SessionLogEventPayload::Command {
            command: CommandEvent::Received {
                receipt: CommandReceipt {
                    sender: fixed_id(61).to_string().parse().unwrap(),
                    content_sha256: "0".repeat(64).parse().unwrap(),
                    action: ReceiptAction::Prompt {
                        prompt: AdmittedPrompt {
                            verb: PromptVerb::Start { auto: false },
                            model: None,
                            mode: None,
                            parts: vec![AdmittedPart::Text {
                                text: "x".repeat(64 * 1024),
                            }],
                            display_alias: None,
                            sender_sequence: None,
                            expires_at_ms: 10_000,
                        },
                    },
                },
            },
        },
    );
    assert_eq!(
        writer.commit_events(key.clone(), None, vec![receipt]).await,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Full
        )),
    );
    assert!(writer.is_idle());
    let full = NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Full);
    assert_eq!(writer.admit_new_turn(key), full);
    let began = clock.monotonic_now();
    let behind = |writer: &SessionLogWriter| {
        let behind = writer.recording_behind(key).unwrap();
        assert_eq!(behind.reason, RecordingBehindReason::Full);
        behind.behind_for.unwrap()
    };
    assert_eq!(behind(&writer), Duration::ZERO);
    let waiter = tokio::spawn({
        let (writer, key) = (Arc::clone(&writer), key.clone());
        async move { writer.until_recording_current(&key).await }
    });
    // Asked for while it is behind, and first looked at when it is over.
    let late_waiter = writer.until_recording_current(key);

    writer.cap_file_pages_for_test(u32::MAX).await.unwrap();
    if hold_other_session {
        // A different session is still preparing work. A lock probe cannot
        // prove space for it. Release it later without sending any request.
        let held = writer.reserve_pending_work(session_input("other").session_key);
        for ms in [50, 100, 200, 400, 800, 1_600, 3_200, 5_000, 5_000] {
            let pause = Duration::from_millis(ms);
            let deadline = clock.monotonic_now().after(pause);
            until("full-file recovery backoff", || {
                clock
                    .active_waits()
                    .iter()
                    .any(|wait| wait.first_polled_at.is_some() && wait.deadline == deadline)
            })
            .await;
            assert_eq!(writer.admit_new_turn(key), full);
            clock.advance(pause).unwrap();
        }
        let due = clock.monotonic_now().after(Duration::from_secs(5));
        until("full-file recovery stays armed", || {
            clock
                .active_waits()
                .iter()
                .any(|wait| wait.first_polled_at.is_some() && wait.deadline == due)
        })
        .await;
        assert_eq!(writer.admit_new_turn(key), full);
        drop(held);
        clock.advance(Duration::from_millis(4_950)).unwrap();
    }
    clock.advance(Duration::from_millis(49)).unwrap();
    assert_eq!(writer.admit_new_turn(key), full);
    assert_eq!(
        behind(&writer),
        clock.monotonic_now().saturating_duration_since(began)
    );
    assert!(!waiter.is_finished());
    clock.advance(Duration::from_millis(1)).unwrap();
    for _ in 0..250_000 {
        if writer.admit_new_turn(key) == NewTurnAdmission::Admitted {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        writer.admit_new_turn(key),
        NewTurnAdmission::Admitted,
        "idle file recovery must not need another save"
    );
    assert_eq!(writer.recording_behind(key), None);
    until("the end of the wait", || waiter.is_finished()).await;
    late_waiter.await;
    assert!(writer.receipt(key, &request).await.unwrap().is_none());
    assert_eq!(
        writer.head(key).await.unwrap().unwrap().newest_event_number,
        0
    );
    stop.cancel();
    running.await.unwrap();
}

/// A save that is given up before it reaches the writer sends no other signal.
#[tokio::test(flavor = "current_thread")]
async fn a_wait_ends_when_the_overdue_work_is_given_up() {
    let folder = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let writer = SessionLogWriter::open_running_for_test(
        &folder.path().join(SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .unwrap();
    let key = session_input("overdue").session_key;
    let work = writer.reserve_pending_work(key.clone());
    clock.advance(Duration::from_millis(1_001)).unwrap();
    assert_eq!(
        writer.recording_behind(&key),
        Some(crate::RecordingBehind {
            reason: RecordingBehindReason::Overdue,
            behind_for: Some(Duration::from_millis(1_001)),
        })
    );
    let waiter = tokio::spawn({
        let (writer, key) = (Arc::clone(&writer), key.clone());
        async move { writer.until_recording_current(&key).await }
    });
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(!waiter.is_finished());

    drop(work);

    until("the end of the wait", || waiter.is_finished()).await;
}
