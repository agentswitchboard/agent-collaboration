//! A mark hands each sender session one entry for every outcome settled before it (R13). An
//! entry the session was not ready for, or that the writer proved it never wrote, waits for the
//! next mark merged with what settled since; one written or possibly written is never offered
//! again. The three passes take turns going first.
use std::{
    collections::VecDeque,
    future::{Future, ready},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use central_link_protocol::ReplyPayload;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{InboxStore, MachineLocalStore};
use tokio::sync::watch;
use workspace_ids::{MessageId, RequestId, SessionId, SessionRef};
use workspace_model::{
    Caller,
    central_mail::{CentralMailAnswer, CentralMailResult},
};

use super::super::{MarkPass, mark_order};

#[path = "outcome_handover_property_test.rs"]
mod property;
use crate::{
    custody_link::outbox_driver::{FlushReport, FlushedWriteAnswer},
    custody_run_group::CustodyRunState,
    handover::{HandoverError, NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeAuthority, NoticeDeferred,
        NoticeFuture,
    },
    handover_task::HandoverRunner,
    outcome_digest::SharedOutcomeDigest,
    recipient_inbox::RecipientInbox,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};

fn sender() -> SessionRef {
    SessionRef {
        machine_id: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
        session_id: "sender".parse().unwrap(),
    }
}

fn request(index: u8) -> RequestId {
    format!("019f0000-0000-7000-8000-0000000001{index:02x}")
        .parse()
        .unwrap()
}

/// `count` accepted writes numbered from `first`, settled for the sender.
fn accepted(first: u8, count: u8) -> FlushReport {
    FlushReport {
        answered: (first..first + count)
            .map(|index| FlushedWriteAnswer {
                request: request(index),
                caller: Caller::Session(sender()),
                target: None,
                reply: ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued {
                    message_id: format!("019f0000-0000-7000-8000-0000000002{index:02x}")
                        .parse::<MessageId>()
                        .unwrap(),
                })),
                notify_sender: true,
            })
            .collect(),
        ..FlushReport::default()
    }
}

struct KnownSession;

impl RecipientSessionDirectory for KnownSession {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(ready(RecipientSessionAnswer::KnownOnce))
    }
}

/// What the sender's session does when custody next asks it to take an entry.
#[derive(Clone, Copy)]
enum Script {
    NotReady,
    Takes(NoticeWriteOutcome),
}

/// A sender session that answers in turn and records each entry it is offered. Asking it
/// with no answer scripted fails the test: no entry is owed.
struct ScriptedSender {
    scripts: Mutex<VecDeque<Script>>,
    offered: Arc<Mutex<Vec<String>>>,
}

struct ScriptedRun {
    outcome: NoticeWriteOutcome,
    offered: Arc<Mutex<Vec<String>>>,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        assert!(
            notice.write_outcomes().is_some(),
            "only outcome entries are owed"
        );
        self.offered.lock().unwrap().push(notice.text());
        Box::pin(ready(self.outcome))
    }
}

impl ManagedNoticePort for ScriptedSender {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let Some(script) = self.scripts.lock().unwrap().pop_front() else {
            panic!(
                "{} was asked for an entry it is not owed",
                target.session_id
            );
        };
        let answer = match script {
            Script::NotReady => Err(NoticeDeferred::WaitingForSession),
            Script::Takes(outcome) => Ok(Box::new(ScriptedRun {
                outcome,
                offered: self.offered.clone(),
            }) as Box<dyn ManagedNoticeRun>),
        };
        Box::pin(ready(answer))
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    outcomes: SharedOutcomeDigest,
    offered: Arc<Mutex<Vec<String>>>,
    runner: HandoverRunner,
    _stop: watch::Sender<CustodyRunState>,
}

impl Fixture {
    async fn start(scripts: Vec<Script>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("machine_local.sqlite");
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
        let inbox = RecipientInbox::new(
            InboxStore::new(MachineLocalStore::open(&database).await.unwrap()),
            sender().machine_id,
            Arc::new(KnownSession),
            clock.clone(),
        );
        let (stop_sender, stop) = watch::channel(CustodyRunState::default());
        let outcomes = SharedOutcomeDigest::default();
        let offered = Arc::default();
        let runner = HandoverRunner::new(
            Arc::new(ScriptedSender {
                scripts: Mutex::new(scripts.into()),
                offered: Arc::clone(&offered),
            }),
            Arc::new(tokio::sync::Mutex::new(inbox)),
            clock.clone(),
            Arc::new(NoticeAuthority::new()),
            stop,
            outcomes.clone(),
        );
        Self {
            _root: root,
            clock,
            outcomes,
            offered,
            runner,
            _stop: stop_sender,
        }
    }

    fn settle(&self, report: &FlushReport) {
        self.outcomes.lock().record_flush_report(report);
    }

    /// Runs one mark's passes before the following mark, then moves to that mark.
    async fn mark(&mut self) -> Vec<String> {
        let now = self.clock.now().unix_millis();
        let following = SyncTime::from_unix_millis((now / 60_000 + 1) * 60_000);
        let mut failures = Vec::new();
        self.runner
            .visit_mark(following, &mut |error: HandoverError| {
                failures.push(error.to_string());
            })
            .await;
        assert!(failures.is_empty(), "{failures:?}");
        self.clock.advance(Duration::from_secs(60)).unwrap();
        std::mem::take(&mut *self.offered.lock().unwrap())
    }
}

fn written(clock: &ManualClock) -> Script {
    Script::Takes(NoticeWriteOutcome::Written {
        taken_at: clock.utc_now(),
    })
}

#[tokio::test]
async fn ten_outcomes_before_a_mark_are_one_entry_and_are_never_offered_again() {
    // Arrange: one scripted take; a second would fail the test.
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
    let mut fixture = Fixture::start(vec![written(&clock)]).await;
    for index in 0..10 {
        fixture.settle(&accepted(index, 1));
    }

    // Act
    let first = fixture.mark().await;
    let second = fixture.mark().await;

    // Assert
    assert_eq!(first, vec!["Outbox outcomes: 10 accepted.".to_owned()]);
    assert!(second.is_empty(), "a written entry is never offered again");
}

#[tokio::test]
async fn a_session_not_ready_gets_its_entry_at_the_next_mark_merged_with_later_outcomes() {
    // Arrange
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
    let mut fixture = Fixture::start(vec![Script::NotReady, written(&clock)]).await;
    fixture.settle(&accepted(0, 3));

    // Act
    let deferred = fixture.mark().await;
    fixture.settle(&accepted(2, 4));
    let merged = fixture.mark().await;

    // Assert: requests 2 overlaps and is counted once: 0..=5.
    assert!(deferred.is_empty());
    assert_eq!(merged, vec!["Outbox outcomes: 6 accepted.".to_owned()]);
}

#[tokio::test]
async fn a_proven_non_write_waits_and_a_possible_write_is_never_repeated() {
    // Arrange
    let mut fixture = Fixture::start(vec![
        Script::Takes(NoticeWriteOutcome::DefinitelyNotWritten(
            NoticePreTakeRefusal::CannotSteer,
        )),
        Script::Takes(NoticeWriteOutcome::SteerNotInjected),
        Script::Takes(NoticeWriteOutcome::NotKnown(
            NoticeUncertainty::WriterOutcomeLost,
        )),
    ])
    .await;
    fixture.settle(&accepted(0, 2));

    // Act
    let refused = fixture.mark().await;
    let not_injected = fixture.mark().await;
    let not_known = fixture.mark().await;
    let after = fixture.mark().await;

    // Assert
    let entry = vec!["Outbox outcomes: 2 accepted.".to_owned()];
    assert_eq!(refused, entry);
    assert_eq!(not_injected, entry);
    assert_eq!(not_known, entry);
    assert!(
        after.is_empty(),
        "an entry that may have been written is not offered again"
    );
    assert!(fixture.outcomes.lock().is_empty());
}

#[tokio::test]
async fn a_proven_non_write_reuses_the_sender_explanation_without_another_lookup() {
    use crate::custody_link::outbox_driver::AppliedSenderNotice;
    use central_link_protocol::message_wait_rpc::{MessageStatusDetailReply, ReportMessageWaits};
    use router_clock::ClockInstant;
    use switchboard_machine_core_store::StoredSenderOutcome;
    use workspace_model::{
        central_mail::{MessageOutcome, MessageStatus},
        message_wait::{MessageStatusDetail, MessageWait, MessageWaitReason},
    };

    struct Details(Mutex<Vec<MessageId>>);
    impl crate::message_waits::MessageWaitPort for Details {
        fn detail<'a>(
            &'a self,
            caller: &'a SessionRef,
            id: MessageId,
            _: ClockInstant,
        ) -> NoticeFuture<'a, crate::message_waits::DetailResult> {
            assert_eq!(caller, &sender());
            self.0.lock().unwrap().push(id);
            let arrived_at = "2030-01-01T00:00:00Z".parse().unwrap();
            Box::pin(ready(Ok(MessageStatusDetailReply {
                detail: Some(MessageStatusDetail {
                    status: MessageStatus::Delivered {
                        arrived_at,
                        deadline_passed: true,
                    },
                    cutoff: "2030-01-01T00:15:00Z".parse().unwrap(),
                    wait: Some(MessageWait {
                        observed_at: arrived_at,
                        reason: MessageWaitReason::Busy,
                    }),
                }),
            })))
        }

        fn report(&self, _: ReportMessageWaits, _: ClockInstant) -> NoticeFuture<'_, bool> {
            panic!("the sender does not submit reports")
        }
    }

    let mut fixture = Fixture::start(vec![
        Script::Takes(NoticeWriteOutcome::SteerNotInjected),
        Script::Takes(NoticeWriteOutcome::NotKnown(
            NoticeUncertainty::WriterOutcomeLost,
        )),
    ])
    .await;
    let port = Arc::new(Details(Mutex::default()));
    fixture.runner.wait_port = Some(port.clone());
    let id: MessageId = "019f0000-0000-7000-8000-000000000002".parse().unwrap();
    fixture.settle(&FlushReport {
        sender_notices: vec![AppliedSenderNotice {
            caller: Caller::Session(sender()),
            notice: StoredSenderOutcome {
                inbox_message_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
                request_id: request(1),
                message_id: id.clone(),
                outcome: MessageOutcome::DeliveredSeenNotConfirmed {
                    arrived_at: "2030-01-01T00:00:00Z".parse().unwrap(),
                },
                reported_at: "2030-01-01T00:15:00Z".parse().unwrap(),
            },
            notify_sender: true,
        }],
        ..FlushReport::default()
    });
    let first = fixture.mark().await;
    assert_eq!(first, fixture.mark().await);
    assert_eq!(
        first,
        [format!(
            "Outbox outcomes: 0 accepted; delivery {}: delivered, not shown by 2030-01-01 00:15 UTC: the session can't take it right now; still readable in its inbox.",
            request(1)
        )]
    );
    assert_eq!(*port.0.lock().unwrap(), [id]);
}

#[tokio::test]
async fn stalled_questions_leave_half_the_visit_to_write_and_never_delay_a_retry() {
    use crate::custody_link::outbox_driver::AppliedSenderNotice;
    use crate::message_waits::{DetailResult, MessageWaitPort};
    use central_link_protocol::message_wait_rpc::ReportMessageWaits;
    use router_clock::ClockInstant;
    use switchboard_machine_core_store::StoredSenderOutcome;
    use workspace_model::central_mail::MessageOutcome;

    struct Stalled(Mutex<Option<tokio::sync::oneshot::Sender<ClockInstant>>>);
    impl MessageWaitPort for Stalled {
        fn detail<'a>(
            &'a self,
            _: &'a SessionRef,
            _: MessageId,
            deadline: ClockInstant,
        ) -> NoticeFuture<'a, DetailResult> {
            self.0
                .lock()
                .unwrap()
                .take()
                .expect("no further questions")
                .send(deadline)
                .unwrap();
            Box::pin(std::future::pending())
        }
        fn report(&self, _: ReportMessageWaits, _: ClockInstant) -> NoticeFuture<'_, bool> {
            panic!("no direct messages waiting")
        }
    }
    let mut fixture = Fixture::start(vec![
        Script::Takes(NoticeWriteOutcome::SteerNotInjected),
        Script::Takes(NoticeWriteOutcome::NotKnown(
            NoticeUncertainty::WriterOutcomeLost,
        )),
    ])
    .await;
    let (tx, started) = tokio::sync::oneshot::channel();
    fixture.runner.wait_port = Some(Arc::new(Stalled(Mutex::new(Some(tx)))));
    let mut report = accepted(0, 1);
    let now = fixture.clock.utc_now();
    for n in 1..=3 {
        report.sender_notices.push(AppliedSenderNotice {
            caller: Caller::Session(sender()),
            notice: StoredSenderOutcome {
                inbox_message_id: format!("019f0000-0000-7000-8000-0000000004{n:02x}")
                    .parse()
                    .unwrap(),
                message_id: format!("019f0000-0000-7000-8000-0000000005{n:02x}")
                    .parse()
                    .unwrap(),
                request_id: request(n),
                outcome: MessageOutcome::DeliveredSeenNotConfirmed { arrived_at: now },
                reported_at: now,
            },
            notify_sender: true,
        });
    }
    fixture.settle(&report);
    let clock = fixture.clock.clone();
    let (first, ()) = tokio::join!(fixture.mark(), async {
        let deadline = started.await.unwrap();
        let half = Duration::from_secs(15);
        assert_eq!(deadline, clock.monotonic_now().after(half));
        clock.advance(half).unwrap();
    });
    assert_eq!(first.len(), 1);
    assert!(first[0].contains("1 accepted"));
    assert_eq!(first[0].matches("delivered, not confirmed seen").count(), 3);
    assert_eq!(fixture.mark().await, first);
}

#[test]
fn the_pass_that_goes_first_moves_on_every_mark() {
    // Arrange
    let all = |_: MarkPass| true;
    let direct_and_board = |pass: MarkPass| pass != MarkPass::Outcomes;
    let mut first = MarkPass::Direct;
    let mut leaders = Vec::new();

    // Act: three marks with every pass busy, then four with outcomes empty.
    for _ in 0..3 {
        let (busy, next) = mark_order(first, all);
        assert_eq!(busy.len(), 3);
        leaders.push(busy[0]);
        first = next;
    }
    for _ in 0..4 {
        let (busy, next) = mark_order(first, direct_and_board);
        assert_eq!(busy.len(), 2);
        leaders.push(busy[0]);
        first = next;
    }
    let (idle, unchanged) = mark_order(first, |_| false);

    // Assert
    assert_eq!(
        leaders,
        vec![
            MarkPass::Direct,
            MarkPass::Board,
            MarkPass::Outcomes,
            MarkPass::Direct,
            MarkPass::Board,
            MarkPass::Direct,
            MarkPass::Board,
        ]
    );
    assert!(idle.is_empty());
    assert_eq!(unchanged, first);
}
