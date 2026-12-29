//! A board notice the writer proved it never wrote waits again even when its first return to
//! waiting fails to commit, and is handed at the next pass; a restart before that return
//! records the still-claimed notice as not known, so it is never offered twice. A claimed
//! notice pruned before its outcome is recorded never strands its session's other notices.
use std::{
    collections::VecDeque,
    future::{Future, ready},
    path::PathBuf,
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
const SECOND: &str = "019f0000-0000-7000-8000-0000000000d2";
const SIXTY_ONE_DAYS_MS: i64 = 61 * 24 * 60 * 60 * 1_000;

/// Work the writer does while it holds the claim, before it reports.
type DuringWrite = Pin<Box<dyn Future<Output = ()> + Send>>;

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
    during_write: Arc<Mutex<Option<DuringWrite>>>,
}

struct ScriptedRun {
    outcome: NoticeWriteOutcome,
    offered: Arc<Mutex<Vec<Vec<MessageId>>>>,
    during_write: Option<DuringWrite>,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        self.offered
            .lock()
            .unwrap()
            .push(notice.board_notices().to_vec());
        let Self {
            outcome,
            during_write,
            ..
        } = *self;
        Box::pin(async move {
            if let Some(during_write) = during_write {
                during_write.await;
            }
            outcome
        })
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
            during_write: self.during_write.lock().unwrap().take(),
        };
        Box::pin(ready(Ok(Box::new(run) as Box<dyn ManagedNoticeRun>)))
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    database: PathBuf,
    clock: Arc<ManualClock>,
    inbox: crate::offer_taker::SharedRecipientInbox,
    offered: Arc<Mutex<Vec<Vec<MessageId>>>>,
    during_write: Arc<Mutex<Option<DuringWrite>>>,
    _stop: watch::Sender<CustodyRunState>,
    stop: watch::Receiver<CustodyRunState>,
}

/// A board notice for the reader naming one post, numbered by `index`.
fn notice_record(message: &str, index: u8, clock: &ManualClock) -> MessageRecord {
    MessageRecord {
        message_id: message.parse().unwrap(),
        sender: MessageSender::Central,
        target: reader(),
        body: MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id: "019f0000-0000-7000-8000-0000000000e1".parse().unwrap(),
                thread_id: None,
                change_id: format!("019f0000-0000-7000-8001-{index:012x}")
                    .parse()
                    .unwrap(),
                position: ChangePosition::try_from(u64::from(index)).unwrap(),
                item: ItemRef::Post(
                    format!("019f0000-0000-7000-8002-{index:012x}")
                        .parse()
                        .unwrap(),
                ),
                actor: "019f0000-0000-7000-8000-0000000000e2".parse().unwrap(),
                event: ChangeEvent::Posted,
            }],
        },
        state: MessageState::Queued,
        source: None,
        created_at: clock.utc_now(),
        updated_at: clock.utc_now(),
    }
}

impl Fixture {
    /// A real SQLite inbox keeping one board notice for the reader.
    async fn start() -> Self {
        Self::keeping(&[NOTICE]).await
    }

    /// A real SQLite inbox keeping each of `notices` for the reader, in order.
    async fn keeping(notices: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("machine_local.sqlite");
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:30Z".parse().unwrap()));
        let store = MachineLocalStore::open(&database).await.unwrap();
        let mut inbox = RecipientInbox::new(
            InboxStore::new(store),
            reader().machine_id,
            Arc::new(KnownSession),
            clock.clone(),
        );
        for (index, notice) in (1..).zip(notices) {
            let record = notice_record(notice, index, &clock);
            let offer =
                ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None)
                    .unwrap();
            inbox.receive_offer(offer, clock.utc_now()).await.unwrap();
        }
        let (stop_sender, stop) = watch::channel(CustodyRunState::default());
        Self {
            _root: root,
            database,
            clock,
            inbox: Arc::new(tokio::sync::Mutex::new(inbox)),
            offered: Arc::default(),
            during_write: Arc::default(),
            _stop: stop_sender,
            stop,
        }
    }

    /// While the next write holds its claim, retention prunes `notice` through a second
    /// connection, as it would once Central confirmed the receipt sixty days on.
    fn prune_during_next_write(&self, notice: &str) {
        let database = self.database.clone();
        let notice: MessageId = notice.parse().unwrap();
        let now_ms = self.clock.now().unix_millis();
        *self.during_write.lock().unwrap() = Some(Box::pin(async move {
            let mut store = InboxStore::new(MachineLocalStore::open(&database).await.unwrap());
            store.mark_receipt_confirmed(&notice, now_ms).await.unwrap();
            let pruned = store
                .prune_past_retention(now_ms + SIXTY_ONE_DAYS_MS)
                .await
                .unwrap();
            assert_eq!(pruned.healthy, 1, "{:?}", pruned.corrupt_rows);
        }));
    }

    fn runner(&self, outcomes: Vec<NoticeWriteOutcome>) -> HandoverRunner {
        HandoverRunner::new(
            Arc::new(ScriptedWriter {
                outcomes: Mutex::new(outcomes.into()),
                offered: self.offered.clone(),
                during_write: self.during_write.clone(),
            }),
            self.inbox.clone(),
            self.clock.clone(),
            Arc::new(NoticeAuthority::new()),
            self.stop.clone(),
            crate::outcome_digest::SharedOutcomeDigest::default(),
        )
    }

    /// The next minute mark after now.
    fn following(&self) -> SyncTime {
        let now = self.clock.now().unix_millis();
        SyncTime::from_unix_millis((now / 60_000 + 1) * 60_000)
    }

    async fn stored_step(&self) -> BoardNoticeHandoff {
        let mut store = InboxStore::new(MachineLocalStore::open(&self.database).await.unwrap());
        let scan = store
            .load_board_notice_handoffs_by_ids(&[NOTICE.parse().unwrap()])
            .await
            .unwrap();
        assert!(scan.corrupt_rows.is_empty());
        scan.healthy[0].handoff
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
    assert_eq!(fixture.stored_step().await, BoardNoticeHandoff::NotKnown);
    assert!(fixture.steps().await.is_empty());
    assert_eq!(fixture.offered.lock().unwrap().len(), 1);
}

/// The two notices' ids, in the order the reader was offered them.
fn both() -> Vec<MessageId> {
    vec![NOTICE.parse().unwrap(), SECOND.parse().unwrap()]
}

#[tokio::test]
async fn a_notice_pruned_while_claimed_never_strands_the_other_notice_in_its_claim() {
    // Arrange: both notices are claimed together; the first is pruned during the write.
    let fixture = Fixture::keeping(&[NOTICE, SECOND]).await;
    let taken_at = fixture.clock.utc_now();
    let mut runner = fixture.runner(vec![
        not_written(),
        NoticeWriteOutcome::Written { taken_at },
    ]);
    fixture.prune_during_next_write(NOTICE);

    // Act
    let first_failures = fixture.pass(&mut runner).await;
    let after_first = fixture.steps().await;
    fixture.next_minute();
    let second_failures = fixture.pass(&mut runner).await;

    // Assert: the second notice waits again and is handed alone at the next pass.
    assert!(first_failures.is_empty(), "{first_failures:?}");
    assert_eq!(after_first, [BoardNoticeHandoff::Waiting]);
    assert!(second_failures.is_empty(), "{second_failures:?}");
    assert_eq!(
        *fixture.offered.lock().unwrap(),
        [both(), vec![SECOND.parse().unwrap()]]
    );
    assert!(fixture.steps().await.is_empty(), "handed");
}

#[tokio::test]
async fn a_kept_return_retried_after_a_store_fault_skips_the_pruned_notice_and_returns_the_other() {
    // Arrange: the first notice is pruned during the write and the return then fails.
    let fixture = Fixture::keeping(&[NOTICE, SECOND]).await;
    let taken_at = fixture.clock.utc_now();
    let mut runner = fixture.runner(vec![
        not_written(),
        NoticeWriteOutcome::Written { taken_at },
    ]);
    fixture.prune_during_next_write(NOTICE);
    fail_the_return(&fixture).await;

    // Act
    let first_failures = fixture.pass(&mut runner).await;
    let after_first = fixture.steps().await;
    fixture.next_minute();
    let second_failures = fixture.pass(&mut runner).await;

    // Assert: the retry settles the surviving notice, which is then handed in that pass.
    assert_eq!(first_failures.len(), 1, "{first_failures:?}");
    assert!(
        matches!(after_first.as_slice(), [BoardNoticeHandoff::Writing { .. }]),
        "{after_first:?}"
    );
    assert!(second_failures.is_empty(), "{second_failures:?}");
    assert!(runner.unsettled_non_writes.is_empty());
    assert_eq!(
        *fixture.offered.lock().unwrap(),
        [both(), vec![SECOND.parse().unwrap()]]
    );
    assert!(fixture.steps().await.is_empty(), "handed");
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
struct ClosedSession;

impl ManagedNoticePort for ClosedSession {
    fn ready<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(ready(Err(NoticeDeferred::NotOpen)))
    }
}

#[tokio::test]
async fn a_closed_session_keeps_a_notice_until_exactly_one_day_then_never_receives_it() {
    let fixture = Fixture::start().await;
    let mut runner = fixture.runner(vec![]);
    runner.port = Arc::new(ClosedSession);
    fixture
        .clock
        .advance(Duration::from_millis(86_399_999))
        .unwrap();
    assert!(fixture.pass(&mut runner).await.is_empty());
    assert_eq!(fixture.stored_step().await, BoardNoticeHandoff::Waiting);
    fixture.clock.advance(Duration::from_millis(1)).unwrap();
    // A readiness probe on this pass would fail the script.
    let mut reopened = fixture.runner(vec![]);
    assert!(fixture.pass(&mut reopened).await.is_empty());
    assert_eq!(fixture.stored_step().await, BoardNoticeHandoff::Expired);
    fixture.next_minute();
    assert!(fixture.pass(&mut reopened).await.is_empty());
    assert!(fixture.offered.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_ready_session_can_receive_just_before_expiry() {
    let fixture = Fixture::start().await;
    fixture
        .clock
        .advance(Duration::from_millis(86_399_999))
        .unwrap();
    let mut runner = fixture.runner(vec![NoticeWriteOutcome::Written {
        taken_at: fixture.clock.utc_now(),
    }]);
    assert!(fixture.pass(&mut runner).await.is_empty());
    assert_eq!(fixture.stored_step().await, BoardNoticeHandoff::Handed);
    assert_eq!(fixture.offered.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_closed_session_does_not_decode_items_until_ready() {
    let fixture = Fixture::start().await;
    let output = std::process::Command::new("sqlite3")
        .arg(&fixture.database)
        .arg("UPDATE inbox_messages SET message_json=json_set(message_json,'$.body.items[0]',42)")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let mut closed = fixture.runner(vec![]);
    closed.port = Arc::new(ClosedSession);
    assert!(fixture.pass(&mut closed).await.is_empty());
    assert!(fixture.inbox.lock().await.take_operator_events().is_empty());
    let mut open = fixture.runner(vec![not_written()]);
    assert!(fixture.pass(&mut open).await.is_empty());
    assert_eq!(fixture.inbox.lock().await.take_operator_events().len(), 1);
    assert!(fixture.offered.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_old_pass_cannot_claim_a_notice_that_expired_during_lookup() {
    let fixture = Fixture::start().await;
    let mut runner = fixture.runner(vec![not_written()]);
    fixture
        .clock
        .advance(Duration::from_millis(86_399_999))
        .unwrap();
    let pass = runner.board_pass(&mut |error| panic!("{error}")).await;
    fixture.clock.advance(Duration::from_millis(1)).unwrap();
    runner
        .run_board_pass(pass, fixture.following(), &mut |error| panic!("{error}"))
        .await;
    assert_eq!(fixture.stored_step().await, BoardNoticeHandoff::Expired);
    assert!(fixture.offered.lock().unwrap().is_empty());
}
