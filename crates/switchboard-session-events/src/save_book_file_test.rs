//! Read the actual committed rows while each report is being emitted. A read
//! after the caller resumes could let a later successful save hide an early claim.
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, SESSION_LOG_FILE_NAME,
    SaveStatus, SessionLogKey, SessionLogWriter,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
    registration_scope_test::StubRegistrationScopeLookup,
    session_log_key,
};
use hegel::generators as gs;
use message_board::SessionRef;
use router_clock::ManualClock;
use session_event_model::{
    InputId, SessionEvent, SessionState, SkillView, StopReason, TurnOutcome,
};
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogStore, StoredSessionLogEvent, TurnEndOutcome,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{
    Event, Metadata, Subscriber,
    span::{Attributes, Id, Record},
    subscriber::DefaultGuard,
};
use uuid::Uuid;

const BEHIND: &str = "session record fell behind";
const CAUGHT_UP: &str = "session record caught up";
const INCOMPLETE: &str = "session record is incomplete";

#[derive(Debug)]
pub(crate) struct SaveReport {
    pub(crate) session: String,
    pub(crate) message: String,
    pub(crate) rows: Vec<StoredSessionLogEvent>,
    fields: BTreeMap<String, String>,
}

struct SaveObserver {
    keys: BTreeMap<String, SessionLogKey>,
    reader: Mutex<SessionLogStore>,
    reports: mpsc::UnboundedSender<SaveReport>,
}

pub(crate) async fn observe_saves(
    path: &Path,
    sessions: impl IntoIterator<Item = SessionRef>,
) -> (DefaultGuard, mpsc::UnboundedReceiver<SaveReport>) {
    let (reports, lines) = mpsc::unbounded_channel();
    let keys = sessions
        .into_iter()
        .map(|session| {
            (
                session.session_id.as_str().to_owned(),
                session_log_key(&session),
            )
        })
        .collect();
    let reader = Mutex::new(SessionLogStore::open(path).await.unwrap());
    let observer = SaveObserver {
        keys,
        reader,
        reports,
    };
    (tracing::subscriber::set_default(observer), lines)
}

impl Subscriber for SaveObserver {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "session_access"
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut message = String::new();
        let mut session = String::new();
        let mut fields = BTreeMap::new();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| match field.name() {
                "message" => message = format!("{value:?}"),
                "session_id" => session = format!("{value:?}").trim_matches('"').to_owned(),
                _ => {
                    fields.insert(field.name().to_owned(), format!("{value:?}"));
                }
            },
        );
        if !matches!(message.as_str(), BEHIND | CAUGHT_UP | INCOMPLETE) {
            return;
        }
        let key = self.keys.get(&session).unwrap();
        // The subscriber runs synchronously on the test's single runtime thread.
        // Only the second connection's SQLite worker needs to progress here.
        let runtime = tokio::runtime::Handle::current();
        let rows = std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let mut reader = self.reader.lock().unwrap();
                    runtime.block_on(async {
                        let Some(head) = reader.head(key).await.unwrap() else {
                            return Vec::new();
                        };
                        reader
                            .events_after(&head.history_id, 0, u32::MAX)
                            .await
                            .unwrap()
                    })
                })
                .join()
                .unwrap()
        });
        self.reports
            .send(SaveReport {
                session,
                message,
                rows,
                fields,
            })
            .unwrap();
    }
}

fn fixed_id(index: u64) -> Uuid {
    Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + index,
        0,
    ))
}

#[tokio::test(flavor = "current_thread")]
async fn rollback_save_reports_its_original_age_once_without_another_book_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(SESSION_LOG_FILE_NAME);
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_id(1), "endpointId": "claude-local"},
        "sessionId": fixed_id(2),
    }))
    .unwrap();
    let id = session.session_id.as_str().to_owned();
    for age_at_rollback in [0, 11] {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let saves = crate::SessionSaves::new(clock.clone(), id.clone());
        let (_capture, mut lines) = observe_saves(&path, [session.clone()]).await;
        assert_eq!(saves.status(), SaveStatus::default());
        clock.advance(Duration::from_secs(age_at_rollback)).unwrap();
        let _pending = saves.take_after_rollback(router_clock::ClockInstant::ZERO);
        if age_at_rollback == 0 {
            tokio::task::yield_now().await;
            assert!(lines.try_recv().is_err());
            clock.advance(Duration::from_secs(10)).unwrap();
        }
        let late = tokio::select! {
            biased;
            line = lines.recv() => line.unwrap(),
            () = async {
                for _ in 0..250_000 {
                    tokio::task::yield_now().await;
                }
            } => panic!("the rollback save never reported its age"),
        };
        assert_eq!(late.message, BEHIND);
        assert_eq!(late.session, id);
        assert_eq!(late.fields["waiting_publications"], "1");
        assert_eq!(
            late.fields["oldest_unsaved_ms"],
            (age_at_rollback.max(10) * 1000).to_string()
        );
        tokio::task::yield_now().await;
        assert!(lines.try_recv().is_err(), "duplicate warning for one save");
    }
}

fn baseline() -> HubPublicationBaseline {
    HubPublicationBaseline {
        state: SessionState::Idle,
        turn_running: false,
        active_turn_id: None,
        capabilities: None,
        settings: None,
        skills: SkillView::Unknown,
        history: HubHistoryAvailability::Available,
    }
}

fn compare_file(line: &SaveReport, expected: &[SessionLogEventPayload]) {
    let payloads = line.rows.iter().enumerate().map(|(offset, row)| {
        assert_eq!(row.event_number, u64::try_from(offset).unwrap() + 1);
        &row.record.payload
    });
    assert!(
        payloads.eq(expected),
        "file at report: {line:?}, expected: {expected:?}"
    );
}

#[derive(Debug)]
struct Episode {
    turns: u64,
    split_at_threshold: bool,
    refuse_last: bool,
}

async fn exercise(episodes: &[Episode]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(SESSION_LOG_FILE_NAME);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, worker) = SessionLogWriter::open(&path, clock.clone(), Default::default())
        .await
        .unwrap();
    writer.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let writer_task = tokio::spawn(worker.run(stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(clock.clone(), Arc::new(StubRegistrationScopeLookup))
            .with_session_log(writer.clone()),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_id(1), "endpointId": "claude-local"},
        "sessionId": fixed_id(2),
    }))
    .unwrap();
    let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
    let inbox_task = tokio::spawn(worker.unwrap().run(stop.clone()));
    let (_capture, mut lines) = observe_saves(&path, [session.clone()]).await;
    let mut expected = Vec::new();
    let mut lost = 0;
    let mut previous = None;
    for (episode, fault) in episodes.iter().enumerate() {
        let incarnation = fixed_id(3 + u64::try_from(episode).unwrap());
        inbox.install_incarnation(previous, incarnation).unwrap();
        previous = Some(incarnation);
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
        let stamp = |sequence| HubPublicationStamp {
            incarnation,
            sequence,
        };
        assert_eq!(
            publisher.publish_rebase(stamp(1), baseline()).await,
            DurablePublicationOutcome::Shown
        );
        let saves = publisher.saves();
        assert_eq!(
            saves.status(),
            SaveStatus {
                unsaved: 0,
                oldest_unsaved_ms: 0,
                trouble: None,
                lost
            }
        );
        let held = hub.hold_history_for_test(session.clone()).await;
        let prefix = expected.len();
        let mut jobs = Vec::new();
        for turn in 0..fault.turns {
            let turn_id = format!("turn-{episode}-{turn}");
            let start = HubPublicationFact::Event(SessionEvent::TurnStarted {
                turn_id: turn_id.clone(),
                input_id: InputId::new(turn_id.clone()).unwrap(),
            });
            let end = HubPublicationFact::Event(SessionEvent::TurnEnded {
                turn_id: turn_id.clone(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            });
            for fact in [start, end] {
                let sequence = 2 + u64::try_from(jobs.len()).unwrap();
                jobs.push(tokio::spawn(publisher.publish_commit(
                    stamp(sequence),
                    vec![fact],
                    0,
                )));
                assert_eq!(saves.status().unsaved, jobs.len());
            }
            expected.push(SessionLogEventPayload::TurnStarted {
                turn_id: turn_id.parse().unwrap(),
            });
            expected.push(SessionLogEventPayload::TurnEnded {
                turn_id: turn_id.parse().unwrap(),
                outcome: TurnEndOutcome::Ended,
            });
        }
        if fault.refuse_last {
            let invalid = HubPublicationFact::Event(SessionEvent::TurnEnded {
                turn_id: "never-started".to_owned(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            });
            let sequence = 2 + u64::try_from(jobs.len()).unwrap();
            jobs.push(tokio::spawn(publisher.publish_commit(
                stamp(sequence),
                vec![invalid],
                0,
            )));
        }
        if fault.split_at_threshold {
            clock.advance(Duration::from_millis(9_999)).unwrap();
            tokio::task::yield_now().await;
            assert!(lines.try_recv().is_err());
            clock.advance(Duration::from_millis(1)).unwrap();
        } else {
            clock.advance(Duration::from_secs(300)).unwrap();
        }
        // History is deliberately locked. There is no writer I/O for these
        // publications yet, so a missing timer is a scheduler standstill.
        let late = tokio::select! {
            biased;
            report = lines.recv() => report.unwrap(),
            () = async {
                for _ in 0..250_000 {
                    tokio::task::yield_now().await;
                }
            } => panic!("no report for blocked history"),
        };
        assert_eq!(late.message, BEHIND);
        assert_eq!(late.session, session.session_id.as_str());
        compare_file(&late, &expected[..prefix]);
        assert_eq!(saves.status().unsaved, jobs.len());
        assert_eq!(saves.status().lost, lost);
        assert_eq!(
            saves.status().oldest_unsaved_ms,
            if fault.split_at_threshold {
                10_000
            } else {
                300_000
            }
        );
        assert_eq!(
            late.fields.get("waiting_publications"),
            Some(&jobs.len().to_string())
        );
        assert_eq!(
            late.fields.get("oldest_unsaved_ms"),
            Some(&saves.status().oldest_unsaved_ms.to_string())
        );
        assert!(lines.try_recv().is_err());
        drop(held);
        let last = jobs.pop().unwrap();
        for job in jobs {
            assert_eq!(job.await.unwrap(), DurablePublicationOutcome::Shown);
        }
        let outcome = last.await.unwrap();
        if fault.refuse_last {
            assert_eq!(outcome, DurablePublicationOutcome::NotShown);
            lost += 1;
        } else {
            assert_eq!(outcome, DurablePublicationOutcome::Shown);
        }
        let recovered = lines.try_recv().unwrap();
        assert_eq!(
            recovered.message,
            if lost == 0 { CAUGHT_UP } else { INCOMPLETE }
        );
        if lost > 0 {
            assert_eq!(
                recovered.fields.get("lost_batches"),
                Some(&lost.to_string())
            );
        }
        assert_eq!(recovered.session, session.session_id.as_str());
        compare_file(&recovered, &expected);
        assert_eq!(
            saves.status(),
            SaveStatus {
                unsaved: 0,
                oldest_unsaved_ms: 0,
                trouble: None,
                lost
            }
        );
        assert!(lines.try_recv().is_err());
    }
    stop.cancel();
    inbox_task.await.unwrap();
    writer_task.await.unwrap();
}

#[test]
fn generated_session_reports_match_the_file_at_the_instant_they_are_emitted() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = [0_usize; 3];
    hegel::Hegel::new(|case| {
        let episodes = (0..case.draw(gs::integers::<u8>().min_value(1).max_value(4)))
            .map(|_| Episode {
                turns: case.draw(gs::integers::<u64>().min_value(1).max_value(5)),
                split_at_threshold: case.draw(gs::booleans()),
                refuse_last: case.draw(gs::booleans()),
            })
            .collect::<Vec<_>>();
        runtime.block_on(exercise(&episodes));
        let mut lost = false;
        for episode in episodes {
            if episode.refuse_last {
                lost = true;
                reached[1] += 1;
            } else if lost {
                reached[2] += 1;
            } else {
                reached[0] += 1;
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(64))
    .run();
    eprintln!("caught up, loss, later incomplete: {reached:?}");
    assert!(reached.into_iter().all(|count| count > 0));
}
