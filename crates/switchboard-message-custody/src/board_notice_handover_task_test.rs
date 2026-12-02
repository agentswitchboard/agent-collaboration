//! A board notice the writer proved it never wrote waits again even when its first return to
//! waiting fails to commit, and is handed at the next pass; a restart before that return
//! records the still-claimed notice as not known, so it is never offered twice.
use std::{
    collections::VecDeque,
    future::{Future, ready},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::DeliveryMessage;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{BoardNoticeHandoff, InboxStore, MachineLocalStore};
use tokio::sync::watch;
use workspace_ids::{MessageId, SessionId, SessionRef};
use workspace_model::{
    ChangeEvent, ChangePosition, ItemRef,
    central_mail::{MessageBody, MessageRecord, MessageSender, MessageState, NoticeItem},
};

use crate::{
    custody_run_group::CustodyRunState,
    handover::{HandoverError, NoticePreTakeRefusal, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeAuthority, NoticeDeferred,
        NoticeFuture,
    },
    handover_task::HandoverRunner,
    recipient_inbox::RecipientInbox,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};

const NOTICE: &str = "019f0000-0000-7000-8000-0000000000d1";

fn reader() -> SessionRef {
    SessionRef {
        machine_id: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
        session_id: "reader".parse().unwrap(),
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

/// A ready writer that reports the scripted outcomes in turn and records each claim it takes.
struct ScriptedWriter {
    outcomes: Mutex<VecDeque<NoticeWriteOutcome>>,
    offered: Arc<Mutex<Vec<Vec<MessageId>>>>,
}

struct ScriptedRun {
    outcome: NoticeWriteOutcome,
    offered: Arc<Mutex<Vec<Vec<MessageId>>>>,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        self.offered
            .lock()
            .unwrap()
            .push(notice.board_notices().to_vec());
        Box::pin(ready(self.outcome))
    }
}

impl ManagedNoticePort for ScriptedWriter {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let Some(outcome) = self.outcomes.lock().unwrap().pop_front() else {
            panic!("{} was asked for an unscripted notice", target.session_id);
        };
        let run = ScriptedRun {
            outcome,
            offered: self.offered.clone(),
        };
        Box::pin(ready(Ok(Box::new(run) as Box<dyn ManagedNoticeRun>)))
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    inbox: crate::offer_taker::SharedRecipientInbox,
    offered: Arc<Mutex<Vec<Vec<MessageId>>>>,
    _stop: watch::Sender<CustodyRunState>,
    stop: watch::Receiver<CustodyRunState>,
}

impl Fixture {
    /// A real SQLite inbox keeping one board notice for the reader.
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
        let store = MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
            .await
            .unwrap();
        let mut inbox = RecipientInbox::new(
            InboxStore::new(store),
            reader().machine_id,
            Arc::new(KnownSession),
            clock.clone(),
        );
        let record = MessageRecord {
            message_id: NOTICE.parse().unwrap(),
            sender: MessageSender::Central,
            target: reader(),
            body: MessageBody::Notice {
                items: vec![NoticeItem {
                    workspace_id: "019f0000-0000-7000-8000-0000000000e1".parse().unwrap(),
                    thread_id: None,
                    change_id: "019f0000-0000-7000-8001-000000000001".parse().unwrap(),
                    position: ChangePosition::try_from(1).unwrap(),
                    item: ItemRef::Post("019f0000-0000-7000-8002-000000000001".parse().unwrap()),
                    actor: "019f0000-0000-7000-8000-0000000000e2".parse().unwrap(),
                    event: ChangeEvent::Posted,
                }],
            },
            state: MessageState::Queued,
            source: None,
            created_at: clock.utc_now(),
            updated_at: clock.utc_now(),
        };
        let offer =
            ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None).unwrap();
        inbox.receive_offer(offer, clock.utc_now()).await.unwrap();
        let (stop_sender, stop) = watch::channel(CustodyRunState::default());
        Self {
            _root: root,
            clock,
            inbox: Arc::new(tokio::sync::Mutex::new(inbox)),
            offered: Arc::default(),
            _stop: stop_sender,
            stop,
        }
    }

    fn runner(&self, outcomes: Vec<NoticeWriteOutcome>) -> HandoverRunner {
        HandoverRunner::new(
            Arc::new(ScriptedWriter {
                outcomes: Mutex::new(outcomes.into()),
                offered: self.offered.clone(),
            }),
            self.inbox.clone(),
            self.clock.clone(),
            Arc::new(NoticeAuthority::new()),
            self.stop.clone(),
        )
    }

    /// The next minute mark after now.
    fn following(&self) -> SyncTime {
        let now = self.clock.now().unix_millis();
        SyncTime::from_unix_millis((now / 60_000 + 1) * 60_000)
    }

    async fn steps(&self) -> Vec<BoardNoticeHandoff> {
        self.inbox
            .lock()
            .await
            .board_notice_handoffs()
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.handoff)
            .collect()
    }

    /// One board pass before the next mark; answers the failures it reported.
    async fn pass(&self, runner: &mut HandoverRunner) -> Vec<String> {
        let mut failures = Vec::new();
        let following = self.following();
        runner
            .visit_board_notices(following, &mut |error: HandoverError| {
                failures.push(error.to_string());
            })
            .await;
        failures
    }

    fn next_minute(&self) {
        self.clock.advance(Duration::from_secs(60)).unwrap();
    }
}

fn not_written() -> NoticeWriteOutcome {
    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake)
}

/// Lets the claim commit and fails the commit that returns the proven non-write to waiting.
async fn fail_the_return(fixture: &Fixture) {
    fixture.inbox.lock().await.board_commits_before_fault = Some(1);
}

#[tokio::test]
async fn a_proven_non_write_whose_return_fails_waits_again_and_is_handed_at_the_next_pass() {
    // Arrange
    let fixture = Fixture::start().await;
    let taken_at = fixture.clock.utc_now();
    let mut runner = fixture.runner(vec![
        not_written(),
        NoticeWriteOutcome::Written { taken_at },
    ]);
    fail_the_return(&fixture).await;

    // Act
    let first_failures = fixture.pass(&mut runner).await;
    let after_first = fixture.steps().await;
    fixture.next_minute();
    let second_failures = fixture.pass(&mut runner).await;
    let after_second = fixture.steps().await;

    // Assert
    assert_eq!(first_failures.len(), 1, "{first_failures:?}");
    assert!(
        matches!(after_first.as_slice(), [BoardNoticeHandoff::Writing { .. }]),
        "the failed return leaves the claim in the store: {after_first:?}"
    );
    assert!(second_failures.is_empty(), "{second_failures:?}");
    assert_eq!(
        *fixture.offered.lock().unwrap(),
        [
            vec![NOTICE.parse::<MessageId>().unwrap()],
            vec![NOTICE.parse().unwrap()]
        ],
        "the notice the session never saw is offered again"
    );
    assert!(after_second.is_empty(), "handed: {after_second:?}");
    assert!(runner.unsettled_non_writes.is_empty());
}

#[tokio::test]
async fn a_return_that_keeps_failing_is_kept_and_reported_at_each_pass() {
    // Arrange
    let fixture = Fixture::start().await;
    let mut runner = fixture.runner(vec![not_written()]);
    fail_the_return(&fixture).await;
    let first = fixture.pass(&mut runner).await;
    fixture.next_minute();
    fixture.inbox.lock().await.board_commits_before_fault = Some(0);

    // Act: the kept return fails again, so nothing is claimed or offered this pass.
    let second = fixture.pass(&mut runner).await;

    // Assert
    assert_eq!((first.len(), second.len()), (1, 1), "{first:?} {second:?}");
    assert_eq!(runner.unsettled_non_writes.len(), 1);
    assert!(matches!(
        fixture.steps().await.as_slice(),
        [BoardNoticeHandoff::Writing { .. }]
    ));
    assert_eq!(fixture.offered.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_restart_before_the_return_commits_records_the_claim_as_not_known() {
    // Arrange: the return fails, then custody stops before the next pass.
    let fixture = Fixture::start().await;
    let mut first_run = fixture.runner(vec![not_written()]);
    fail_the_return(&fixture).await;
    fixture.pass(&mut first_run).await;
    drop(first_run);
    fixture.next_minute();

    // Act: a fresh runner holds nothing in memory; it recovers, then passes.
    let mut restarted = fixture.runner(vec![]);
    let mut recovery_failures = Vec::new();
    restarted
        .recover_board_notice_writing(&mut |error: HandoverError| {
            recovery_failures.push(error.to_string());
        })
        .await;
    let failures = fixture.pass(&mut restarted).await;

    // Assert: the claim is never offered again after the restart.
    assert!(recovery_failures.is_empty(), "{recovery_failures:?}");
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(fixture.steps().await, [BoardNoticeHandoff::NotKnown]);
    assert_eq!(fixture.offered.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_settlement_of_a_write_that_happened_is_never_returned() {
    // Arrange: the writer took the notice, and recording that fails.
    let fixture = Fixture::start().await;
    let taken_at = fixture.clock.utc_now();
    let mut runner = fixture.runner(vec![NoticeWriteOutcome::Written { taken_at }]);
    fail_the_return(&fixture).await;

    // Act
    let failures = fixture.pass(&mut runner).await;
    fixture.next_minute();
    let later = fixture.pass(&mut runner).await;

    // Assert: only a proven non-write is kept for a later return.
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(later.is_empty(), "{later:?}");
    assert!(runner.unsettled_non_writes.is_empty());
    assert!(matches!(
        fixture.steps().await.as_slice(),
        [BoardNoticeHandoff::Writing { .. }]
    ));
    assert_eq!(fixture.offered.lock().unwrap().len(), 1);
}
