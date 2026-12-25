//! A busy or full session log must retain every accepted record across unrelated sessions.
use super::*;
use crate::save_book_file_test::{SaveReport, observe_saves};
use message_board::SessionRef;
use owner_inbox::{
    HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
};
use router_clock::{ManualClock, RuntimeClock};
use session_event_model::{
    DraftItemBody, InputId, ItemCorrelation, ItemFamily, SessionEvent, SessionState, SkillView,
    SourceItemKey, StopReason, TurnOutcome, TypedItemFact,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc, time::Duration};
use switchboard_session_log::{SessionLogEventPayload, StoredSessionLogEvent, TurnEndOutcome};
use switchboard_session_payloads::{AssistantBody, BoundedText, ItemBody};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn fixed_id(index: u64) -> Uuid {
    Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + index,
        0,
    ))
}

struct Turn {
    session: SessionRef,
    incarnation: Uuid,
    publisher: DurablePublisher,
}

impl Turn {
    async fn open(
        hub: &Arc<ProviderSessionEventHub>,
        index: u64,
        stop: &CancellationToken,
    ) -> Self {
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": fixed_id(0), "endpointId": "claude-local"},
            "sessionId": fixed_id(index),
        }))
        .unwrap();
        let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
        let incarnation = fixed_id(index + 100);
        inbox.install_incarnation(None, incarnation).unwrap();
        tokio::spawn(worker.unwrap().run(stop.clone()));
        let publisher = DurablePublisher::for_hub_session(hub, &session, inbox);
        let turn = Self {
            session,
            incarnation,
            publisher,
        };
        let baseline = HubPublicationBaseline {
            state: SessionState::Idle,
            turn_running: false,
            active_turn_id: None,
            capabilities: None,
            settings: None,
            skills: SkillView::Unknown,
            history: HubHistoryAvailability::Available,
        };
        assert_eq!(
            turn.publisher.publish_rebase(turn.stamp(1), baseline).await,
            DurablePublicationOutcome::Shown
        );
        let started = HubPublicationFact::Event(SessionEvent::TurnStarted {
            turn_id: "turn-1".into(),
            input_id: InputId::new("input").unwrap(),
        });
        assert_eq!(
            turn.publisher
                .publish_commit(turn.stamp(2), vec![started], 0)
                .await,
            DurablePublicationOutcome::Shown
        );
        turn
    }

    fn stamp(&self, sequence: u64) -> HubPublicationStamp {
        HubPublicationStamp {
            incarnation: self.incarnation,
            sequence,
        }
    }

    fn body(&self, index: u64) -> String {
        format!(
            "{}-reply-{index}-{}",
            self.session.session_id.as_str(),
            "x".repeat(64 * 1024)
        )
    }

    fn send(&self, jobs: &mut Vec<JoinHandle<DurablePublicationOutcome>>) {
        for index in 0..2 {
            let correlation = ItemCorrelation {
                family: ItemFamily::AgentMessage,
                source_key: SourceItemKey::AgentNamed(format!("reply-{index}")),
            };
            let facts = vec![
                HubPublicationFact::Item(TypedItemFact::Drafted {
                    correlation: correlation.clone(),
                    body: DraftItemBody::Assistant(AssistantBody::Message {
                        text: BoundedText::whole(self.body(index)),
                    }),
                }),
                HubPublicationFact::Item(TypedItemFact::Completed { correlation }),
            ];
            jobs.push(tokio::spawn(self.publisher.publish_commit(
                self.stamp(3 + index),
                facts,
                0,
            )));
        }
        let end = HubPublicationFact::Event(SessionEvent::TurnEnded {
            turn_id: "turn-1".into(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        });
        jobs.push(tokio::spawn(self.publisher.publish_commit(
            self.stamp(5),
            vec![end],
            0,
        )));
    }

    async fn assert_saved(&self, writer: &SessionLogWriter) -> SessionLogDurableCut {
        let cut = writer
            .durable_cut(self.publisher.session_key(), 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            cut.events.len(),
            4,
            "a busy file lost an answer or turn end"
        );
        for (offset, event) in cut.events.iter().enumerate() {
            assert_eq!(event.event_number, u64::try_from(offset).unwrap() + 1);
        }
        let mut events = cut.events.iter().map(|event| &event.record.payload);
        assert!(
            matches!(events.next(), Some(SessionLogEventPayload::TurnStarted { turn_id }) if turn_id.as_str() == "turn-1")
        );
        for index in 0..2 {
            let Some(SessionLogEventPayload::ItemFinished { item }) = events.next() else {
                panic!("missing finished reply {index}");
            };
            assert!(matches!(&item.body, ItemBody::Assistant {
                body: AssistantBody::Message { text }, ..
            } if text.text() == self.body(index)));
        }
        assert!(
            matches!(events.next(), Some(SessionLogEventPayload::TurnEnded {
            turn_id, outcome: TurnEndOutcome::Ended,
        }) if turn_id.as_str() == "turn-1")
        );
        cut
    }
}

type SaveLines = tokio::sync::mpsc::UnboundedReceiver<SaveReport>;

fn read_reports(
    lines: &mut SaveLines,
    message: &str,
) -> BTreeMap<String, Vec<StoredSessionLogEvent>> {
    let mut reports = BTreeMap::new();
    while let Ok(report) = lines.try_recv() {
        assert_eq!(report.message, message);
        assert!(
            reports.insert(report.session, report.rows).is_none(),
            "duplicate {message}"
        );
    }
    reports
}

async fn wait_for_writer_condition(
    writer: &SessionLogWriter,
    turn: &Turn,
    stage: &str,
    done: impl Fn() -> bool,
) {
    for _ in 0..250_000 {
        if done() {
            return;
        }
        if !writer.is_idle() {
            // One read serializes with the worker before counting a step.
            // D41 reservations may remain outstanding during a retry pause.
            let _head = writer.head(turn.publisher.session_key()).await.unwrap();
        }
        tokio::task::yield_now().await;
    }
    panic!("no progress after 250000 scheduler steps: {stage}");
}

async fn assert_retrying(
    writer: &SessionLogWriter,
    clock: &ManualClock,
    turns: &[Turn],
    reason: RecordingBehindReason,
    delay_ms: u64,
    lines: &mut SaveLines,
) {
    let deadline = clock.monotonic_now().after(Duration::from_millis(delay_ms));
    // The writer also probes a busy file every 50 ms.
    let waiters =
        turns.len() + usize::from(reason == RecordingBehindReason::Busy && delay_ms == 50);
    wait_for_writer_condition(writer, &turns[0], "all session retries armed", || {
        clock
            .active_waits()
            .iter()
            .filter(|wait| wait.first_polled_at.is_some() && wait.deadline == deadline)
            .count()
            >= waiters
    })
    .await;
    let age_ms = u64::try_from(
        clock
            .monotonic_now()
            .saturating_duration_since(router_clock::ClockInstant::ZERO)
            .as_millis(),
    )
    .unwrap();
    let mut reports = read_reports(lines, "session record fell behind");
    for turn in turns {
        let key = turn.publisher.session_key();
        assert_eq!(
            writer.recording_health(key),
            RecordingHealth::Behind(reason),
            "session {} at {age_ms} ms during {delay_ms} ms retry, pending {:?}",
            turn.session.session_id.as_str(),
            turn.publisher.saves().status()
        );
        assert_eq!(
            turn.publisher.admit_new_turn(),
            NewTurnAdmission::RefusedWhileBehind(reason)
        );
        assert_eq!(
            turn.publisher.saves().status(),
            SaveStatus {
                unsaved: 3,
                lost: 0,
                oldest_unsaved_ms: age_ms,
                trouble: Some(reason),
            }
        );
        let cut = writer.durable_cut(key, 0).await.unwrap().unwrap();
        assert_eq!(
            cut.events.len(),
            1,
            "a later batch overtook the waiting answer"
        );
        if age_ms == 10_000 {
            assert_eq!(
                reports.remove(turn.session.session_id.as_str()).unwrap(),
                cut.events
            );
        }
    }
    assert!(reports.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn five_minutes_of_file_trouble_keep_every_sessions_answers_in_order() {
    retry_after_trouble(AfterTrouble::SpaceFreed).await;
}

#[tokio::test(flavor = "current_thread")]
async fn writer_exit_wakes_waiting_retries_and_reports_loss_without_another_clock_step() {
    retry_after_trouble(AfterTrouble::WriterExited).await;
}

enum AfterTrouble {
    SpaceFreed,
    WriterExited,
}

async fn retry_after_trouble(after: AfterTrouble) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::open(&path, clock.clone(), RecordingBudget::default())
        .await
        .unwrap();
    writer.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let writer_stop = stop.child_token();
    let worker = tokio::spawn(task.run(writer_stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(
            clock.clone(),
            Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
        )
        .with_session_log(writer.clone()),
    );
    let turns = [
        Turn::open(&hub, 1, &stop).await,
        Turn::open(&hub, 2, &stop).await,
    ];
    let (_capture, mut lines) =
        observe_saves(&path, turns.iter().map(|turn| turn.session.clone())).await;
    let mut holder = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .unwrap();
    let mut jobs = Vec::new();
    for turn in &turns {
        turn.send(&mut jobs);
    }
    assert_retrying(
        &writer,
        &clock,
        &turns,
        RecordingBehindReason::Busy,
        50,
        &mut lines,
    )
    .await;
    clock.advance(Duration::from_secs(10)).unwrap();
    assert_retrying(
        &writer,
        &clock,
        &turns,
        RecordingBehindReason::Busy,
        100,
        &mut lines,
    )
    .await;
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    if matches!(after, AfterTrouble::WriterExited) {
        // Only the writer ends. The inboxes stay live and both retry timers
        // are still in the future, so neither can account for the wake.
        writer_stop.cancel();
        worker.await.unwrap();
        wait_for_writer_condition(&writer, &turns[0], "writer exit during retry", || {
            jobs.iter().all(JoinHandle::is_finished)
        })
        .await;
        for job in jobs {
            assert_eq!(job.await.unwrap(), DurablePublicationOutcome::NotShown);
        }
        let mut reports = read_reports(&mut lines, "session record is incomplete");
        for turn in &turns {
            assert_eq!(
                turn.publisher.saves().status(),
                SaveStatus {
                    unsaved: 0,
                    lost: 3,
                    oldest_unsaved_ms: 0,
                    trouble: None,
                }
            );
            let cut = writer
                .durable_cut(turn.publisher.session_key(), 0)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(cut.events.len(), 1);
            assert_eq!(
                reports.remove(turn.session.session_id.as_str()).unwrap(),
                cut.events
            );
        }
        assert!(reports.is_empty());
        stop.cancel();
        return;
    }
    writer.cap_file_pages_for_test(1).await.unwrap();
    // Cross the remaining deadlines in small steps and one large jump.
    // Both sessions must still have a five-second retry at five minutes.
    for (advance_ms, retry_ms) in [
        (50_000, 200),
        (200, 400),
        (400, 800),
        (800, 1_600),
        (1_600, 3_200),
        (3_200, 5_000),
        (233_800, 5_000),
    ] {
        clock.advance(Duration::from_millis(advance_ms)).unwrap();
        assert_retrying(
            &writer,
            &clock,
            &turns,
            RecordingBehindReason::Full,
            retry_ms,
            &mut lines,
        )
        .await;
    }
    assert_eq!(
        clock.monotonic_now(),
        router_clock::ClockInstant::ZERO.after(Duration::from_secs(300))
    );
    assert!(!jobs.iter().any(JoinHandle::is_finished));
    writer.cap_file_pages_for_test(u32::MAX).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    wait_for_writer_condition(&writer, &turns[0], "all receipts after recovery", || {
        jobs.iter().all(JoinHandle::is_finished)
    })
    .await;
    for job in jobs {
        assert_eq!(job.await.unwrap(), DurablePublicationOutcome::Shown);
    }
    // These rows came from another connection at the exact instant each
    // line was emitted. A later commit cannot repair an early claim.
    let mut reports = read_reports(&mut lines, "session record caught up");
    for turn in &turns {
        assert_eq!(turn.publisher.saves().status(), SaveStatus::default());
        assert_eq!(turn.publisher.admit_new_turn(), NewTurnAdmission::Admitted);
        let cut = turn.assert_saved(&writer).await;
        assert_eq!(
            reports.remove(turn.session.session_id.as_str()).unwrap(),
            cut.events
        );
    }
    assert!(reports.is_empty());
    stop.cancel();
    worker.await.unwrap();
}
