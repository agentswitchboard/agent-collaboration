//! Generated marks of write outcomes through the real outcome pass (R13): at every mark each
//! sender session with anything settled is asked once and offered at most one entry, whose
//! accepted count and lines match an independent model exactly. An entry the session was not
//! ready for, or that the writer proved it never wrote, returns and merges with later outcomes;
//! one written or possibly written is gone.
use std::{
    collections::{BTreeMap, BTreeSet},
    future::ready,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_protocol::ReplyPayload;
use hegel::generators as gs;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    EndedWrite, InboxStore, MachineLocalStore, OutboxCancellation, OutboxWriteTarget,
    StoredSenderOutcome,
};
use tokio::sync::watch;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Caller, Timestamp,
    central_mail::{
        CentralMailAnswer, CentralMailRefusal, CentralMailResult, MessageOutcome, MessageRefusal,
    },
};

use super::{KnownSession, request, sender};
use crate::{
    custody_link::outbox_driver::{AppliedSenderNotice, FlushReport, FlushedWriteAnswer},
    custody_run_group::CustodyRunState,
    handover::{HandoverError, NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeAuthority, NoticeDeferred,
        NoticeFuture,
    },
    handover_task::HandoverRunner,
    outcome_digest::SharedOutcomeDigest,
    recipient_inbox::RecipientInbox,
};

/// How one write settled for its sender.
#[derive(Clone, Copy, Debug)]
enum Settled {
    Accepted,
    CentralRefused,
    EndedNotSent,
    EndedNotConfirmed,
    StillWaiting,
    DeliveryNotConfirmed,
    DeliveredSeenNotConfirmed,
    DeliveryRefused,
}

const SETTLED: [Settled; 8] = [
    Settled::Accepted,
    Settled::CentralRefused,
    Settled::EndedNotSent,
    Settled::EndedNotConfirmed,
    Settled::StillWaiting,
    Settled::DeliveryNotConfirmed,
    Settled::DeliveredSeenNotConfirmed,
    Settled::DeliveryRefused,
];

/// What a sender session does when the outcome pass asks it at one mark.
#[derive(Clone, Copy, Debug)]
enum Answer {
    NotReady,
    Written,
    NotKnown,
    SteerNotInjected,
    SteerRefused,
    ProvenNotWritten,
}

const ANSWERS: [Answer; 6] = [
    Answer::NotReady,
    Answer::Written,
    Answer::NotKnown,
    Answer::SteerNotInjected,
    Answer::SteerRefused,
    Answer::ProvenNotWritten,
];

const REACH: [&str; 16] = [
    "accepted offered",
    "central refusal offered",
    "ended not sent offered",
    "ended not confirmed offered",
    "still waiting offered",
    "delivery not confirmed offered",
    "delivered seen not confirmed offered",
    "delivery refused offered",
    "not ready waits",
    "written is gone",
    "not known is gone",
    "steer not injected waits",
    "steer refused waits",
    "proven non-write waits",
    "a returned entry merged with later outcomes",
    "several sessions offered at one mark",
];

/// Required observations, counted after their assertions pass.
struct Reach(BTreeMap<&'static str, usize>);

impl Reach {
    fn new() -> Self {
        Self(REACH.iter().map(|label| (*label, 0)).collect())
    }

    fn mark(&mut self, label: &'static str) {
        *self.0.get_mut(label).unwrap() += 1;
    }

    fn assert_all_reached(&self) {
        let unreached: Vec<_> = self
            .0
            .iter()
            .filter_map(|(label, count)| (*count == 0).then_some(*label))
            .collect();
        assert!(
            unreached.is_empty(),
            "unreached: {unreached:?}; counts {:?}",
            self.0
        );
    }
}

fn session(index: u8) -> SessionRef {
    SessionRef {
        machine_id: sender().machine_id,
        session_id: format!("sender-{index}").parse().unwrap(),
    }
}

fn message(write: u8, base: u8) -> MessageId {
    format!("019f0000-0000-7000-8000-000000000{base}{write:02x}")
        .parse()
        .unwrap()
}

fn settled_report(caller: &SessionRef, write: u8, settled: Settled) -> FlushReport {
    let answer = |reply| FlushedWriteAnswer {
        request: request(write),
        caller: Caller::Session(caller.clone()),
        target: Some(OutboxWriteTarget::Session { to: session(9) }),
        reply,
        notify_sender: true,
    };
    let ended = |reason| EndedWrite {
        caller: Caller::Session(caller.clone()),
        request_id: request(write),
        target: OutboxWriteTarget::Session { to: session(9) },
        reason,
        notify_sender: true,
    };
    let delivery = |outcome| AppliedSenderNotice {
        caller: Caller::Session(caller.clone()),
        notice: StoredSenderOutcome {
            inbox_message_id: message(write, 3),
            message_id: message(write, 2),
            request_id: request(write),
            outcome,
            reported_at: chrono::DateTime::from_timestamp_millis(1_893_456_000_000).unwrap(),
        },
        notify_sender: true,
    };
    let mut report = FlushReport::default();
    match settled {
        Settled::Accepted => {
            report
                .answered
                .push(answer(ReplyPayload::Mail(CentralMailResult::Done(
                    CentralMailAnswer::Queued {
                        message_id: message(write, 2),
                    },
                ))))
        }
        Settled::CentralRefused => {
            report
                .answered
                .push(answer(ReplyPayload::Mail(CentralMailResult::Refused(
                    CentralMailRefusal::RecipientSessionEnded { target: session(9) },
                ))))
        }
        Settled::EndedNotSent => report
            .ended
            .push(ended(OutboxCancellation::NotSentWithin15Minutes)),
        Settled::EndedNotConfirmed => report
            .ended
            .push(ended(OutboxCancellation::NotConfirmedWithin15Minutes)),
        Settled::StillWaiting => {
            report
                .sender_notices
                .push(delivery(MessageOutcome::StillWaiting {
                    arrived_at: None,
                    cutoff: "2030-01-08T00:00:10Z".parse().unwrap(),
                }));
        }
        Settled::DeliveryNotConfirmed => report
            .sender_notices
            .push(delivery(MessageOutcome::DeliveryNotConfirmed)),
        Settled::DeliveredSeenNotConfirmed => {
            report
                .sender_notices
                .push(delivery(MessageOutcome::DeliveredSeenNotConfirmed {
                    arrived_at: "2030-01-01T00:00:10Z".parse().unwrap(),
                }));
        }
        Settled::DeliveryRefused => {
            report
                .sender_notices
                .push(delivery(MessageOutcome::Refused {
                    reason: MessageRefusal::CannotSteer,
                }));
        }
    }
    report
}

/// The independent model of what one session is owed: accepted writes, and the latest line
/// per write and line kind (refusal, ending, delivery), in request then kind order.
#[derive(Clone, Default)]
struct Owed {
    accepted: BTreeSet<u8>,
    lines: BTreeMap<(u8, u8), Line>,
}

/// A settled outcome the entry lists on its own line; accepted writes are only counted.
#[derive(Clone, Copy, Debug)]
enum Line {
    CentralRefused,
    EndedNotSent,
    EndedNotConfirmed,
    StillWaiting,
    DeliveryNotConfirmed,
    DeliveredSeenNotConfirmed,
    DeliveryRefused,
}

impl Line {
    /// The entry's line kind: refusal, ending or delivery outcome.
    fn kind(self) -> u8 {
        match self {
            Self::CentralRefused => 0,
            Self::EndedNotSent | Self::EndedNotConfirmed => 1,
            Self::StillWaiting
            | Self::DeliveryNotConfirmed
            | Self::DeliveredSeenNotConfirmed
            | Self::DeliveryRefused => 2,
        }
    }
}

impl Owed {
    fn record(&mut self, write: u8, settled: Settled) {
        let line = match settled {
            Settled::Accepted => {
                self.accepted.insert(write);
                return;
            }
            Settled::CentralRefused => Line::CentralRefused,
            Settled::EndedNotSent => Line::EndedNotSent,
            Settled::EndedNotConfirmed => Line::EndedNotConfirmed,
            Settled::StillWaiting => Line::StillWaiting,
            Settled::DeliveryNotConfirmed => Line::DeliveryNotConfirmed,
            Settled::DeliveredSeenNotConfirmed => Line::DeliveredSeenNotConfirmed,
            Settled::DeliveryRefused => Line::DeliveryRefused,
        };
        self.lines.insert((write, line.kind()), line);
    }

    fn is_empty(&self) -> bool {
        self.accepted.is_empty() && self.lines.is_empty()
    }

    fn text(&self) -> String {
        let mut text = format!("Outbox outcomes: {} accepted", self.accepted.len());
        for ((write, _), line) in &self.lines {
            let request = request(*write);
            let words = match line {
                Line::CentralRefused => {
                    format!("refused {request}: the recipient session has ended")
                }
                Line::EndedNotSent => format!("ended {request}: not sent"),
                Line::EndedNotConfirmed => {
                    format!("ended {request}: not confirmed, may have been delivered")
                }
                Line::StillWaiting => format!(
                    "delivery {request}: still waiting (trying until 2030-01-08 00:00 UTC); its Mac is away"
                ),
                Line::DeliveryNotConfirmed => {
                    format!("delivery {request}: not delivered, cancelled")
                }
                Line::DeliveredSeenNotConfirmed => {
                    format!("delivery {request}: delivered, not confirmed seen")
                }
                Line::DeliveryRefused => {
                    format!("delivery {request}: refused (the recipient was in a turn)")
                }
            };
            text.push_str("; ");
            text.push_str(&words);
        }
        text.push('.');
        text
    }

    fn reach_offered(&self, reach: &mut Reach) {
        if !self.accepted.is_empty() {
            reach.mark("accepted offered");
        }
        for line in self.lines.values() {
            reach.mark(match line {
                Line::CentralRefused => "central refusal offered",
                Line::EndedNotSent => "ended not sent offered",
                Line::EndedNotConfirmed => "ended not confirmed offered",
                Line::StillWaiting => "still waiting offered",
                Line::DeliveryNotConfirmed => "delivery not confirmed offered",
                Line::DeliveredSeenNotConfirmed => "delivered seen not confirmed offered",
                Line::DeliveryRefused => "delivery refused offered",
            });
        }
    }
}

/// Sender sessions that answer with their drawn answer for the current mark, and count every
/// time they are asked.
struct DrawnSenders {
    answers: BTreeMap<SessionRef, Vec<Answer>>,
    mark: AtomicUsize,
    asked: Mutex<BTreeMap<(SessionRef, usize), usize>>,
    offered: Arc<Mutex<Vec<(SessionRef, String)>>>,
    taken_at: Timestamp,
}

struct DrawnRun {
    target: SessionRef,
    outcome: NoticeWriteOutcome,
    offered: Arc<Mutex<Vec<(SessionRef, String)>>>,
}

impl ManagedNoticeRun for DrawnRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        assert!(notice.write_outcomes().is_some(), "only entries are owed");
        assert_eq!(notice.target(), &self.target);
        self.offered
            .lock()
            .unwrap()
            .push((self.target.clone(), notice.text()));
        Box::pin(ready(self.outcome))
    }
}

impl ManagedNoticePort for DrawnSenders {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let mark = self.mark.load(Ordering::SeqCst);
        *self
            .asked
            .lock()
            .unwrap()
            .entry((target.clone(), mark))
            .or_default() += 1;
        let outcome = match self.answers[target][mark] {
            Answer::NotReady => return Box::pin(ready(Err(NoticeDeferred::WaitingForSession))),
            Answer::Written => NoticeWriteOutcome::Written {
                taken_at: self.taken_at,
            },
            Answer::NotKnown => NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
            Answer::SteerNotInjected => NoticeWriteOutcome::SteerNotInjected,
            Answer::SteerRefused => NoticeWriteOutcome::SteerRefused,
            Answer::ProvenNotWritten => {
                NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
            }
        };
        Box::pin(ready(Ok(Box::new(DrawnRun {
            target: target.clone(),
            outcome,
            offered: Arc::clone(&self.offered),
        }) as Box<dyn ManagedNoticeRun>)))
    }
}

/// One generated history: who settled what before which mark, and how each session answers.
struct History {
    sessions: u8,
    marks: usize,
    settlements: Vec<(usize, u8, u8, Settled)>,
    answers: BTreeMap<SessionRef, Vec<Answer>>,
}

fn draw_history(case: &hegel::TestCase) -> History {
    let sessions = case.draw(gs::integers::<u8>().min_value(1).max_value(5));
    let marks = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let outcomes = case.draw(gs::integers::<usize>().min_value(1).max_value(50));
    let settlements = (0..outcomes)
        .map(|_| {
            let mark = case.draw(gs::integers::<usize>().min_value(0).max_value(marks - 1));
            let sender = case.draw(gs::integers::<u8>().min_value(0).max_value(sessions - 1));
            let write = case.draw(gs::integers::<u8>().min_value(0).max_value(19));
            let settled = SETTLED[case.draw(gs::integers::<usize>().max_value(SETTLED.len() - 1))];
            (mark, sender, write, settled)
        })
        .collect();
    let answers = (0..sessions)
        .map(|sender| {
            let per_mark = (0..marks)
                .map(|_| ANSWERS[case.draw(gs::integers::<usize>().max_value(ANSWERS.len() - 1))])
                .collect();
            (session(sender), per_mark)
        })
        .collect();
    History {
        sessions,
        marks,
        settlements,
        answers,
    }
}

#[test]
fn every_mark_offers_each_sender_session_at_most_one_exact_entry() {
    let mut reach = Reach::new();
    hegel::Hegel::new(|case| {
        let history = draw_history(&case);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_history(history, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    eprintln!("outcome pass reach: {:?}", reach.0);
    reach.assert_all_reached();
}

async fn run_history(history: History, reach: &mut Reach) {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
    let inbox = RecipientInbox::new(
        InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
                .await
                .unwrap(),
        ),
        sender().machine_id,
        Arc::new(KnownSession),
        clock.clone(),
    );
    let (_stop_sender, stop) = watch::channel(CustodyRunState::default());
    let outcomes = SharedOutcomeDigest::default();
    let offered = Arc::default();
    let senders = Arc::new(DrawnSenders {
        answers: history.answers.clone(),
        mark: AtomicUsize::new(0),
        asked: Mutex::default(),
        offered: Arc::clone(&offered),
        taken_at: clock.utc_now(),
    });
    let mut runner = HandoverRunner::new(
        senders.clone(),
        Arc::new(tokio::sync::Mutex::new(inbox)),
        clock.clone(),
        Arc::new(NoticeAuthority::new()),
        stop,
        outcomes.clone(),
    );
    let mut owed: BTreeMap<u8, Owed> = BTreeMap::new();
    let mut returned: BTreeSet<u8> = BTreeSet::new();

    for mark in 0..history.marks {
        // Arrange: this mark's settlements, each in its own flush report.
        for (_, sender, write, settled) in history.settlements.iter().filter(|(at, ..)| *at == mark)
        {
            outcomes.lock().record_flush_report(&settled_report(
                &session(*sender),
                *write,
                *settled,
            ));
            owed.entry(*sender).or_default().record(*write, *settled);
            if returned.contains(sender) {
                reach.mark("a returned entry merged with later outcomes");
            }
        }

        // Act: one mark's passes, then the clock moves to the following mark.
        senders.mark.store(mark, Ordering::SeqCst);
        let now = clock.now().unix_millis();
        let following = SyncTime::from_unix_millis((now / 60_000 + 1) * 60_000);
        let mut failures = Vec::new();
        runner
            .visit_mark(following, &mut |error: HandoverError| {
                failures.push(error.to_string());
            })
            .await;
        clock.advance(Duration::from_secs(60)).unwrap();
        let offered_now = std::mem::take(&mut *offered.lock().unwrap());

        // Assert
        assert!(failures.is_empty(), "{failures:?}");
        let mut expected_offers = 0;
        for sender in 0..history.sessions {
            let target = session(sender);
            let asked = senders
                .asked
                .lock()
                .unwrap()
                .get(&(target.clone(), mark))
                .copied()
                .unwrap_or(0);
            let to_this: Vec<&String> = offered_now
                .iter()
                .filter(|(to, _)| to == &target)
                .map(|(_, text)| text)
                .collect();
            let model = owed.get(&sender).cloned().unwrap_or_default();
            if model.is_empty() {
                assert_eq!(asked, 0, "{target:?} owed nothing but was asked");
                assert!(to_this.is_empty());
                continue;
            }
            assert_eq!(asked, 1, "{target:?} asked {asked} times at mark {mark}");
            let answer = history.answers[&target][mark];
            if let Answer::NotReady = answer {
                assert!(to_this.is_empty(), "a session not ready is never offered");
                returned.insert(sender);
                reach.mark("not ready waits");
                continue;
            }
            assert_eq!(to_this, vec![&model.text()], "at mark {mark}");
            expected_offers += 1;
            model.reach_offered(reach);
            match answer {
                Answer::Written | Answer::NotKnown => {
                    owed.remove(&sender);
                    returned.remove(&sender);
                    reach.mark(if matches!(answer, Answer::Written) {
                        "written is gone"
                    } else {
                        "not known is gone"
                    });
                }
                _ => {
                    returned.insert(sender);
                    reach.mark(match answer {
                        Answer::SteerNotInjected => "steer not injected waits",
                        Answer::SteerRefused => "steer refused waits",
                        _ => "proven non-write waits",
                    });
                }
            }
        }
        assert_eq!(offered_now.len(), expected_offers, "{offered_now:?}");
        if expected_offers > 1 {
            reach.mark("several sessions offered at one mark");
        }
    }

    // Assert: exactly the entries never written still wait, each the model's text.
    let waiting: BTreeMap<SessionRef, String> = outcomes
        .lock()
        .take_all()
        .into_iter()
        .map(|(target, summary)| (target, summary.format_text()))
        .collect();
    let expected: BTreeMap<SessionRef, String> = owed
        .iter()
        .filter(|(_, model)| !model.is_empty())
        .map(|(sender, model)| (session(*sender), model.text()))
        .collect();
    assert_eq!(waiting, expected);
}
