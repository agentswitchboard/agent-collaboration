//! Kept board notices reach a ready session as one notice, at most once; and one session's
//! failure is reported while every other session is still served in the same mark (notices O2).
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Integration fixtures fail at the unexpected writer call, store row or peer command."
)]

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use router_clock::{ManualClock, RuntimeClock};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_machine_core_store::{
    BoardNoticeHandoff, DirectHandoff, InboxDecision, InboxStore, MachineLocalStore,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyRunGroup, CustodyTaskEvent, CustodyTaskHandle, custody_task},
    handover::{NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
    recipient_inbox::{InboxOfferResult, RecipientInbox},
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    ChangeEvent, ChangePosition, ItemRef, PostText,
    central_mail::{
        MessageBody, MessageDelivery, MessageRecord, MessageSender, MessageState, NoticeItem,
    },
};

use super::{
    batch_limits::custody_with_store,
    batch_replay::{KnownRecipient, ScriptedBatchLane, new_admission},
    custody_task::ObserveTask,
    inbox_custody::recipient_session,
    outbox_timing::manual_clock,
};

const MARK_MS: i64 = 1_763_380_800_000;
const MINUTE: Duration = Duration::from_secs(60);
const TO_FIRST_MARK: Duration = Duration::from_secs(20);
const WORKSPACE: &str = "019f0000-0000-7000-8000-0000000000e1";

/// What one scripted session does when custody next asks whether it can take input.
#[derive(Clone, Copy)]
enum ScriptedSession {
    NotReady(NoticeDeferred),
    Takes(NoticeWriteOutcome),
    /// The writer takes the claim and never reports, as when the Router stops mid-write.
    NeverAnswers,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct OfferedNotice {
    session: String,
    text: String,
    board_notices: Vec<MessageId>,
}

/// A managed session writer that answers per session and records every notice it is offered.
struct ScriptedNoticePort {
    scripts: Mutex<BTreeMap<String, VecDeque<ScriptedSession>>>,
    ready_calls: watch::Sender<usize>,
    offered: Arc<watch::Sender<Vec<OfferedNotice>>>,
}

impl ScriptedNoticePort {
    fn new<'script>(
        scripts: impl IntoIterator<Item = (&'script str, Vec<ScriptedSession>)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(
                scripts
                    .into_iter()
                    .map(|(session, script)| (session.to_owned(), script.into()))
                    .collect(),
            ),
            ready_calls: watch::channel(0).0,
            offered: Arc::new(watch::channel(Vec::new()).0),
        })
    }

    async fn wait_for_ready_calls(&self, count: usize) {
        let mut calls = self.ready_calls.subscribe();
        calls.wait_for(|calls| *calls >= count).await.unwrap();
    }

    async fn wait_for_offers(&self, count: usize) -> Vec<OfferedNotice> {
        let mut offered = self.offered.subscribe();
        offered
            .wait_for(|offered| offered.len() >= count)
            .await
            .unwrap()
            .clone()
    }

    fn ready_calls(&self) -> usize {
        *self.ready_calls.borrow()
    }

    fn offered(&self) -> Vec<OfferedNotice> {
        self.offered.borrow().clone()
    }
}

struct ScriptedRun {
    answer: Option<NoticeWriteOutcome>,
    offered: Arc<watch::Sender<Vec<OfferedNotice>>>,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        let taken = notice.while_live(|| {
            self.offered.send_modify(|offered| {
                offered.push(OfferedNotice {
                    session: notice.target().session_id.as_str().to_owned(),
                    text: notice.text(),
                    board_notices: notice.board_notices().to_vec(),
                });
            });
        });
        let answer = self.answer;
        Box::pin(async move {
            if taken.is_none() {
                return NoticeWriteOutcome::DefinitelyNotWritten(
                    NoticePreTakeRefusal::RejectedBeforeTake,
                );
            }
            match answer {
                Some(outcome) => outcome,
                None => std::future::pending().await,
            }
        })
    }
}

impl ManagedNoticePort for ScriptedNoticePort {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        self.ready_calls.send_modify(|calls| *calls += 1);
        let next = self
            .scripts
            .lock()
            .unwrap()
            .get_mut(target.session_id.as_str())
            .and_then(VecDeque::pop_front);
        let answer = match next {
            Some(ScriptedSession::NotReady(deferred)) => Err(deferred),
            Some(ScriptedSession::Takes(outcome)) => Ok(Some(outcome)),
            Some(ScriptedSession::NeverAnswers) => Ok(None),
            None => panic!(
                "session {} was asked for an unscripted notice",
                target.session_id
            ),
        };
        let offered = self.offered.clone();
        Box::pin(async move {
            answer.map(|answer| {
                Box::new(ScriptedRun { answer, offered }) as Box<dyn ManagedNoticeRun>
            })
        })
    }
}

fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: recipient_session().machine_id,
        session_id: name.parse().unwrap(),
    }
}

fn notice_item(index: u8) -> NoticeItem {
    NoticeItem {
        workspace_id: WORKSPACE.parse().unwrap(),
        thread_id: None,
        change_id: format!("019f0000-0000-7000-8001-{index:012x}")
            .parse()
            .unwrap(),
        position: ChangePosition::try_from(u64::from(index) + 1).unwrap(),
        item: ItemRef::Post(
            format!("019f0000-0000-7000-8002-{index:012x}")
                .parse()
                .unwrap(),
        ),
        actor: "019f0000-0000-7000-8000-0000000000e2".parse().unwrap(),
        event: ChangeEvent::Posted,
    }
}

fn board_offer(message: &str, target: &str, clock: &ManualClock) -> ValidatedDeliveryOffer {
    let tail = message
        .rsplit('-')
        .next()
        .and_then(|last| u64::from_str_radix(last, 16).ok())
        .and_then(|value| u8::try_from(value % 256).ok())
        .unwrap();
    let record = MessageRecord {
        message_id: message.parse().unwrap(),
        sender: MessageSender::Central,
        target: session(target),
        body: MessageBody::Notice {
            items: vec![notice_item(tail)],
        },
        state: MessageState::Queued,
        source: None,
        created_at: clock.utc_now(),
        updated_at: clock.utc_now(),
    };
    ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None).unwrap()
}

fn direct_offer(message: &str, target: &str) -> ValidatedDeliveryOffer {
    let offered = DeliveryMessage::Direct(DirectOfferMessage {
        message_id: message.parse().unwrap(),
        sender: MessageSender::Central,
        target: session(target),
        body: DirectOfferBody::Direct {
            body: PostText::try_from("ship it".to_owned()).unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
    });
    ValidatedDeliveryOffer::new(
        Box::new(offered),
        Some(TimeLeft::try_from(600_000).unwrap()),
    )
    .unwrap()
}

/// Keeps each offer in the inbox before custody starts, as an earlier link turn did.
async fn keep(database: &Path, clock: &Arc<ManualClock>, offers: Vec<ValidatedDeliveryOffer>) {
    let mut inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(database).await.unwrap()),
        recipient_session().machine_id,
        Arc::new(KnownRecipient),
        clock.clone(),
    );
    for offer in offers {
        assert_eq!(
            inbox.receive_offer(offer, clock.utc_now()).await.unwrap(),
            InboxOfferResult::Recorded {
                decision: InboxDecision::Accepted
            }
        );
    }
}

async fn custody_over(
    database: &Path,
    clock: &Arc<ManualClock>,
    port: Arc<ScriptedNoticePort>,
) -> CustodyLink {
    let machine = recipient_session().machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    custody_with_store(database, lane, clock.clone(), clock.clone(), machine)
        .await
        .with_notice_port(port)
}

/// A running custody unit. Its caller handle stays open so the worker keeps running.
struct RunningCustody {
    _calls: CustodyTaskHandle,
    group: CustodyRunGroup,
    events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
}

fn start(custody: CustodyLink) -> RunningCustody {
    let (observed, events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(observed)));
    RunningCustody {
        _calls: calls,
        group,
        events,
    }
}

/// Stops custody and returns every failure it reported.
async fn stop(running: RunningCustody) -> Vec<String> {
    let RunningCustody {
        _calls,
        group,
        mut events,
    } = running;
    group.request_stop();
    group.join().await.unwrap();
    let mut failures = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let CustodyTaskEvent::Failed(error) = event {
            failures.push(error.to_string());
        }
    }
    failures
}

type Steps = Vec<(String, BoardNoticeHandoff)>;

/// Waits until the stored unfinished board notices satisfy `settled`; a handed notice leaves
/// this view.
async fn until_board_steps(database: &Path, settled: impl Fn(&Steps) -> bool) -> Steps {
    let mut store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    let mut steps = Vec::new();
    for _ in 0..1_000 {
        let scan = store.scan_board_notice_handoffs().await.unwrap();
        assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
        steps = scan
            .healthy
            .into_iter()
            .map(|row| (row.message_id.as_str().to_owned(), row.handoff))
            .collect();
        if settled(&steps) {
            return steps;
        }
        tokio::task::yield_now().await;
    }
    panic!("the stored board-notice handover never settled: {steps:?}");
}

fn step(steps: &Steps, message: &str) -> Option<BoardNoticeHandoff> {
    steps
        .iter()
        .find(|(id, _)| id == message)
        .map(|(_, step)| *step)
}

fn written(clock: &ManualClock) -> ScriptedSession {
    ScriptedSession::Takes(NoticeWriteOutcome::Written {
        taken_at: clock.utc_now(),
    })
}

fn board_text(changes: usize) -> String {
    let noun = if changes == 1 { "change" } else { "changes" };
    format!(
        "You have {changes} new board {noun} in workspace {WORKSPACE}. Read them with inbox_fetch."
    )
}

const FIRST: &str = "019f0000-0000-7000-8000-0000000000d1";
const SECOND: &str = "019f0000-0000-7000-8000-0000000000d2";
const LATER: &str = "019f0000-0000-7000-8000-0000000000d3";

#[tokio::test]
async fn kept_board_notices_reach_a_ready_session_once_as_one_notice() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = manual_clock(MARK_MS - 20_000);
    keep(
        &database,
        &clock,
        vec![
            board_offer(FIRST, "reader", &clock),
            board_offer(SECOND, "reader", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("reader", vec![written(&clock)]),
        ("other", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: the first mark hands both notices; at the next mark only a new notice is offered.
    clock.advance(TO_FIRST_MARK).unwrap();
    let first_mark = port.wait_for_offers(1).await;
    until_board_steps(&database, Vec::is_empty).await;
    keep(&database, &clock, vec![board_offer(LATER, "other", &clock)]).await;
    clock.advance(MINUTE).unwrap();
    port.wait_for_offers(2).await;
    until_board_steps(&database, Vec::is_empty).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        first_mark,
        [OfferedNotice {
            session: "reader".to_owned(),
            text: board_text(2),
            board_notices: vec![FIRST.parse().unwrap(), SECOND.parse().unwrap()],
        }]
    );
    assert_eq!(
        port.offered().get(1).map(|offer| offer.session.as_str()),
        Some("other")
    );
    assert_eq!(
        port.ready_calls(),
        2,
        "the handed notices are never offered again"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn a_write_interrupted_by_a_restart_is_not_known_and_never_offered_again() {
    // Arrange: the Router stops while the session writer holds the claimed notice.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = manual_clock(MARK_MS - 20_000);
    keep(
        &database,
        &clock,
        vec![board_offer(FIRST, "reader", &clock)],
    )
    .await;
    let first_run = ScriptedNoticePort::new([("reader", vec![ScriptedSession::NeverAnswers])]);
    let running = start(custody_over(&database, &clock, first_run.clone()).await);
    clock.advance(TO_FIRST_MARK).unwrap();
    first_run.wait_for_offers(1).await;
    until_board_steps(&database, |steps| {
        matches!(step(steps, FIRST), Some(BoardNoticeHandoff::Writing { .. }))
    })
    .await;
    stop(running).await;
    keep(
        &database,
        &clock,
        vec![board_offer(LATER, "reader", &clock)],
    )
    .await;
    let second_run = ScriptedNoticePort::new([("reader", vec![written(&clock)])]);

    // Act: the restarted custody unit recovers, then reaches the next mark.
    let running = start(custody_over(&database, &clock, second_run.clone()).await);
    clock.advance(MINUTE).unwrap();
    second_run.wait_for_offers(1).await;
    let steps = until_board_steps(&database, |steps| step(steps, LATER).is_none()).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        steps,
        [(FIRST.to_owned(), BoardNoticeHandoff::NotKnown)],
        "the interrupted write is recorded as not known"
    );
    assert_eq!(
        second_run.offered(),
        [OfferedNotice {
            session: "reader".to_owned(),
            text: board_text(1),
            board_notices: vec![LATER.parse().unwrap()],
        }],
        "the restarted unit hands only the later notice"
    );
    assert_eq!(second_run.ready_calls(), 1);
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn an_uncertain_write_is_never_retried_and_a_busy_session_is_offered_at_the_next_mark() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = manual_clock(MARK_MS - 20_000);
    keep(
        &database,
        &clock,
        vec![
            board_offer(FIRST, "uncertain", &clock),
            board_offer(SECOND, "busy", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        (
            "uncertain",
            vec![ScriptedSession::Takes(NoticeWriteOutcome::NotKnown(
                NoticeUncertainty::WriterOutcomeLost,
            ))],
        ),
        (
            "busy",
            vec![
                ScriptedSession::NotReady(NoticeDeferred::WaitingForSession),
                written(&clock),
            ],
        ),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act
    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_ready_calls(2).await;
    let first_mark = until_board_steps(&database, |steps| {
        step(steps, FIRST) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    clock.advance(MINUTE).unwrap();
    port.wait_for_offers(2).await;
    let second_mark = until_board_steps(&database, |steps| step(steps, SECOND).is_none()).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        first_mark,
        [
            (FIRST.to_owned(), BoardNoticeHandoff::NotKnown),
            (SECOND.to_owned(), BoardNoticeHandoff::Waiting),
        ],
        "the busy session keeps its notice waiting"
    );
    assert_eq!(
        second_mark,
        [(FIRST.to_owned(), BoardNoticeHandoff::NotKnown)]
    );
    assert_eq!(
        port.ready_calls(),
        3,
        "the uncertain notice is never offered again"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

const ALPHA_DIRECT: &str = "019f0000-0000-7000-8000-0000000000c1";
const BRAVO_DIRECT: &str = "019f0000-0000-7000-8000-0000000000c2";
const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000c3";
const BRAVO_BOARD: &str = "019f0000-0000-7000-8000-0000000000c4";

#[tokio::test]
async fn one_session_s_failure_is_reported_and_the_next_session_is_served_in_the_same_mark() {
    // Arrange: alpha's writer reports a take after its message's cutoff, which custody
    // refuses; bravo comes after alpha in the pass.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = manual_clock(MARK_MS - 20_000);
    keep(
        &database,
        &clock,
        vec![
            direct_offer(ALPHA_DIRECT, "alpha"),
            direct_offer(BRAVO_DIRECT, "bravo"),
            board_offer(ALPHA_BOARD, "alpha", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let after_cutoff = ScriptedSession::Takes(NoticeWriteOutcome::Written {
        taken_at: clock.utc_now() + chrono::Duration::days(1),
    });
    let port = ScriptedNoticePort::new([
        ("alpha", vec![after_cutoff, written(&clock)]),
        ("bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: one mark, and no other. The board pass follows the direct pass in the same mark, so
    // once both board notices are handed the direct pass has finished.
    clock.advance(TO_FIRST_MARK).unwrap();
    until_board_steps(&database, Vec::is_empty).await;
    let offered = port.offered();
    let failures = stop(running).await;
    let mut store = InboxStore::new(MachineLocalStore::open(&database).await.unwrap());
    let scan = store.scan_direct_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
    let direct = scan.healthy;

    // Assert
    assert_eq!(
        offered
            .iter()
            .map(|offer| offer.session.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "bravo", "alpha", "bravo"],
        "after alpha's failure, bravo's message and both sessions' board notices are offered"
    );
    assert_eq!(
        failures.len(),
        1,
        "alpha's failure is reported once: {failures:?}"
    );
    let handoff = |message: &str| {
        direct
            .iter()
            .find(|row| row.message_id.as_str() == message)
            .map(|row| row.handoff)
    };
    assert!(
        matches!(handoff(BRAVO_DIRECT), Some(DirectHandoff::Seen { .. })),
        "bravo was told in the same mark: {direct:?}"
    );
    assert!(
        matches!(handoff(ALPHA_DIRECT), Some(DirectHandoff::Writing { .. })),
        "alpha's refused write stays claimed for restart recovery: {direct:?}"
    );
}
