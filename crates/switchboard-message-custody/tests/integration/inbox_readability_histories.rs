//! A message accepted for a session stays in its inbox for the 60 days it is kept, whatever
//! happened to its notice, unless that notice was refused.
//!
//! The histories commit the production handover machine's transitions through SQLite. The
//! expected inbox is kept apart, from the arrivals, the refusals and the clock alone.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "An impossible fixture step must fail its history."
)]

use hegel::{TestCase, generators as gs};
use router_clock::{ManualClock, RuntimeClock};
use state_machine_core::StateMachine;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffChange, DirectHandoffRow, HandoffCommit, InboxDecision,
    InboxOfferExpiry, InboxRefusalReason, InboxStore, MachineLocalStore, NoticeAttemptId,
};
use switchboard_message_custody::handover::{
    DirectHandoffMachine, Handoff, HandoffEvent, NoticePreTakeRefusal, NoticeUncertainty,
    NoticeWriteOutcome,
};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

use super::{board_notice_fixtures::session, outbox_timing::manual_clock};

const START_MS: i64 = 1_763_380_800_000;
const WINDOW: Duration = Duration::from_secs(15 * 60);
const KEPT: Duration = Duration::from_secs(60 * 24 * 60 * 60);
const SESSIONS: [&str; 2] = ["alpha", "bravo"];

#[derive(Clone, Copy, Debug)]
enum WriteAnswer {
    Written,
    NotInjected,
    Refused,
    CannotSteer,
    TurnedAway,
    Lost,
    /// The writer never reports, as when the Router stops mid-write.
    NoAnswer,
}

const ANSWERS: [WriteAnswer; 7] = [
    WriteAnswer::Written,
    WriteAnswer::NotInjected,
    WriteAnswer::Refused,
    WriteAnswer::CannotSteer,
    WriteAnswer::TurnedAway,
    WriteAnswer::Lost,
    WriteAnswer::NoAnswer,
];

struct Arrival {
    id: MessageId,
    session: &'static str,
    arrived: Timestamp,
    accepted: bool,
    notice_refused: bool,
    kept: bool,
}

#[derive(Default)]
struct Reach {
    unseen: AtomicUsize,
    refused: AtomicUsize,
    past_sixty_days: AtomicUsize,
    recovered: AtomicUsize,
}

struct History {
    path: PathBuf,
    store: InboxStore,
    clock: Arc<ManualClock>,
    arrivals: Vec<Arrival>,
}

async fn open(path: &Path) -> InboxStore {
    InboxStore::new(MachineLocalStore::open(path).await.unwrap())
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap()
}

impl History {
    async fn arrive(&mut self, name: &'static str, accepted: bool) {
        let now = self.clock.utc_now();
        let id: MessageId = format!("019f0000-0000-7000-8000-{:012x}", self.arrivals.len() + 1)
            .parse()
            .unwrap();
        let message = MessageRecord::queued_central(
            id.clone(),
            session(name),
            MessageBody::Direct {
                body: "ship it".to_owned().try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
            now,
        );
        let decision = if accepted {
            InboxDecision::Accepted
        } else {
            InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession,
            }
        };
        let expiry = Timestamp::from_timestamp_millis(now.timestamp_millis() + millis(WINDOW));
        self.store
            .record_delivery(
                &message,
                decision,
                now.timestamp_millis(),
                InboxOfferExpiry::DirectWithExpiry(expiry.unwrap()),
            )
            .await
            .unwrap();
        self.store
            .mark_receipt_confirmed(&id, now.timestamp_millis())
            .await
            .unwrap();
        self.arrivals.push(Arrival {
            id,
            session: name,
            arrived: now,
            accepted,
            notice_refused: false,
            kept: true,
        });
    }

    async fn rows(&mut self) -> Vec<DirectHandoffRow> {
        let scan = self.store.scan_direct_handoffs().await.unwrap();
        assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
        scan.healthy
    }

    async fn commit(&mut self, row: &DirectHandoffRow, event: HandoffEvent) -> DirectHandoff {
        let (next, _) = DirectHandoffMachine::transition(&Handoff::from(row), event)
            .unwrap_or_else(|error| panic!("{event:?} on {:?}: {error:?}", row.handoff));
        let change = DirectHandoffChange {
            message_id: row.message_id.clone(),
            expected: row.handoff,
            next: next.phase,
        };
        assert_eq!(
            self.store
                .compare_and_set_direct_handoffs(&row.target, &[change], self.clock.utc_now())
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
        next.phase
    }

    /// One notice mark over every waiting message, each answered in its own way.
    async fn mark(&mut self, answers: &[WriteAnswer]) {
        let now = self.clock.utc_now();
        let attempt = NoticeAttemptId::mint(now);
        let waiting = self
            .rows()
            .await
            .into_iter()
            .filter(|row| row.handoff == DirectHandoff::Waiting);
        for (mut row, answer) in waiting.zip(answers.iter().cycle()) {
            row.handoff = self
                .commit(&row, HandoffEvent::EligibleAtMark { attempt, now })
                .await;
            if !matches!(row.handoff, DirectHandoff::Writing { .. }) {
                continue;
            }
            let outcome = match answer {
                WriteAnswer::Written => NoticeWriteOutcome::Written { taken_at: now },
                WriteAnswer::NotInjected => NoticeWriteOutcome::SteerNotInjected,
                WriteAnswer::Refused => NoticeWriteOutcome::SteerRefused,
                WriteAnswer::CannotSteer => {
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
                }
                WriteAnswer::TurnedAway => {
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RunChanged)
                }
                WriteAnswer::Lost => {
                    NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
                }
                WriteAnswer::NoAnswer => continue,
            };
            self.commit(
                &row,
                HandoffEvent::WriteFinished {
                    attempt,
                    outcome,
                    now,
                },
            )
            .await;
            if matches!(answer, WriteAnswer::Refused | WriteAnswer::CannotSteer) {
                let arrival = self
                    .arrivals
                    .iter_mut()
                    .find(|arrival| arrival.id == row.message_id)
                    .unwrap();
                arrival.notice_refused = true;
            }
        }
    }

    async fn cutoff(&mut self) {
        let now = self.clock.utc_now();
        for row in self.rows().await {
            if row.handoff == DirectHandoff::Waiting && now >= row.expires_at {
                self.commit(&row, HandoffEvent::Cutoff { now }).await;
            }
        }
    }

    async fn restart(&mut self, reach: &Reach) {
        self.store = open(&self.path).await;
        let writing = self.store.scan_writing_direct_handoffs().await.unwrap();
        for row in writing.healthy {
            self.commit(&row, HandoffEvent::RecoverWriting).await;
            reach.recovered.fetch_add(1, Relaxed);
        }
    }

    async fn retire_old_messages(&mut self) {
        let now = self.clock.utc_now().timestamp_millis();
        let pruned = self.store.prune_past_retention(now).await.unwrap();
        assert!(pruned.corrupt_rows.is_empty(), "{:?}", pruned.corrupt_rows);
        for arrival in &mut self.arrivals {
            arrival.kept &= now - arrival.arrived.timestamp_millis() < millis(KEPT);
        }
    }

    async fn check(&mut self, reach: &Reach) {
        let unseen = self
            .rows()
            .await
            .iter()
            .filter(|row| row.handoff == DirectHandoff::NotSeen { reason: None })
            .count();
        for name in SESSIONS {
            let target: SessionRef = session(name);
            let mut expected: Vec<_> = self
                .arrivals
                .iter()
                .filter(|arrival| arrival.session == name)
                .filter(|arrival| arrival.accepted && arrival.kept && !arrival.notice_refused)
                .map(|arrival| (arrival.arrived, arrival.id.clone()))
                .collect();
            expected.sort_by(|one, other| other.cmp(one));
            let expected: Vec<_> = expected.into_iter().map(|(_, id)| id).collect();
            let page = self
                .store
                .direct_inbox_messages(&target, 100)
                .await
                .unwrap();
            assert!(page.corrupt_rows.is_empty());
            let shown: Vec<_> = page.healthy.into_iter().map(|row| row.message_id).collect();
            assert_eq!(shown, expected, "inbox of {name}");
            for arrival in &self.arrivals {
                let found = self
                    .store
                    .direct_inbox_message(&target, &arrival.id)
                    .await
                    .unwrap();
                assert_eq!(found.healthy.is_some(), expected.contains(&arrival.id));
            }
        }
        reach.unseen.fetch_add(unseen, Relaxed);
        for arrival in &self.arrivals {
            if arrival.notice_refused {
                reach.refused.fetch_add(1, Relaxed);
            }
            if !arrival.kept {
                reach.past_sixty_days.fetch_add(1, Relaxed);
            }
        }
    }
}

async fn run_history(case: &TestCase, reach: &Reach) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut history = History {
        store: open(&path).await,
        path,
        clock: manual_clock(START_MS),
        arrivals: Vec::new(),
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(6).max_value(24)) {
        match case.draw(gs::integers::<u8>().max_value(10)) {
            0..=2 => {
                let name = case.draw(gs::sampled_from(SESSIONS.to_vec()));
                let refused_at_intake = case.draw(gs::integers::<u8>().max_value(5)) == 5;
                history.arrive(name, !refused_at_intake).await;
            }
            3 | 4 => {
                let answers = case.draw(
                    gs::vecs(gs::sampled_from(ANSWERS.to_vec()))
                        .min_size(1)
                        .max_size(4),
                );
                history.mark(&answers).await;
            }
            5 => history.cutoff().await,
            6 => history.restart(reach).await,
            7 => {
                let step = case.draw(gs::integers::<u64>().max_value(millis_u64(WINDOW) * 2));
                history.clock.advance(Duration::from_millis(step)).unwrap();
            }
            8 => {
                // Either side of the sixty days as often as anywhere before them.
                let days = if case.draw(gs::booleans()) {
                    case.draw(gs::integers::<u64>().min_value(59).max_value(61))
                } else {
                    case.draw(gs::integers::<u64>().min_value(1).max_value(58))
                };
                let step = Duration::from_secs(days * 24 * 60 * 60);
                history.clock.advance(step).unwrap();
            }
            9 => {
                // The Router stops while the writer holds the notices of this mark.
                history.mark(&[WriteAnswer::NoAnswer]).await;
                history.restart(reach).await;
            }
            _ => history.retire_old_messages().await,
        }
        history.check(reach).await;
    }
}

fn millis_u64(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap()
}

#[test]
fn an_accepted_message_is_readable_for_sixty_days_unless_its_notice_was_refused() {
    let reach = Reach::default();
    hegel::Hegel::new(|case: TestCase| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_history(&case, &reach));
    })
    .settings(
        hegel::Settings::new()
            .test_cases(150)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    for (name, count) in [
        ("unseen", &reach.unseen),
        ("refused", &reach.refused),
        ("past sixty days", &reach.past_sixty_days),
        ("recovered", &reach.recovered),
    ] {
        eprintln!("{name}: {}", count.load(Relaxed));
        assert!(
            count.load(Relaxed) > 0,
            "no generated history reached {name}"
        );
    }
}
