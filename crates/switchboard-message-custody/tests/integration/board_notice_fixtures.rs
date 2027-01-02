//! Fixtures the board-notice handover cases share: a scripted managed writer per session, kept
//! board and direct offers, a running custody unit, and reads of the stored handover steps.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Integration fixtures fail at the unexpected writer call, store row or peer command."
)]

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use router_clock::{ClockNow, ManualClock};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_machine_core_store::{
    BoardNoticeHandoff, InboxDecision, InboxStore, MachineLocalStore,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyRunGroup, CustodyTaskEvent, CustodyTaskHandle, custody_task},
    handover::{NoticePreTakeRefusal, NoticeWriteOutcome},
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

pub(super) const MARK_MS: i64 = 1_763_380_800_000;
pub(super) const MINUTE: Duration = Duration::from_secs(60);
pub(super) const TO_FIRST_MARK: Duration = Duration::from_secs(20);
pub(super) const WORKSPACE: &str = "019f0000-0000-7000-8000-0000000000e1";

/// What one scripted session does when custody next asks whether it can take input.
#[derive(Clone, Copy)]
pub(super) enum ScriptedSession {
    NotReady(NoticeDeferred),
    Takes(NoticeWriteOutcome),
    /// The writer takes the claim and never reports, as when the Router stops mid-write.
    NeverAnswers,
    /// The session never says whether it can take input.
    StallsReady,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct OfferedNotice {
    pub(super) session: String,
    pub(super) text: String,
    pub(super) board_notices: Vec<MessageId>,
}

/// A managed session writer that answers per session and records every notice it is offered.
pub(super) struct ScriptedNoticePort {
    scripts: Mutex<BTreeMap<String, VecDeque<ScriptedSession>>>,
    ready_calls: watch::Sender<Vec<String>>,
    claim_counts: Arc<Mutex<Vec<usize>>>,
    offered: Arc<watch::Sender<Vec<OfferedNotice>>>,
}

impl ScriptedNoticePort {
    pub(super) fn new<'script>(
        scripts: impl IntoIterator<Item = (&'script str, Vec<ScriptedSession>)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(
                scripts
                    .into_iter()
                    .map(|(session, script)| (session.to_owned(), script.into()))
                    .collect(),
            ),
            ready_calls: watch::channel(Vec::new()).0,
            claim_counts: Arc::default(),
            offered: Arc::new(watch::channel(Vec::new()).0),
        })
    }

    pub(super) async fn wait_for_ready_calls(&self, count: usize) {
        let mut calls = self.ready_calls.subscribe();
        calls.wait_for(|calls| calls.len() >= count).await.unwrap();
    }

    pub(super) async fn wait_for_offers(&self, count: usize) -> Vec<OfferedNotice> {
        let mut offered = self.offered.subscribe();
        offered
            .wait_for(|offered| offered.len() >= count)
            .await
            .unwrap()
            .clone()
    }

    pub(super) fn ready_calls(&self) -> usize {
        self.ready_calls.borrow().len()
    }

    /// The sessions custody asked, in the order it asked them.
    pub(super) fn ready_order(&self) -> Vec<String> {
        self.ready_calls.borrow().clone()
    }

    pub(super) fn offered(&self) -> Vec<OfferedNotice> {
        self.offered.borrow().clone()
    }

    pub(super) fn claim_counts(&self) -> Vec<usize> {
        self.claim_counts.lock().unwrap().clone()
    }
}

struct ScriptedRun {
    answer: Option<NoticeWriteOutcome>,
    claim_counts: Arc<Mutex<Vec<usize>>>,
    offered: Arc<watch::Sender<Vec<OfferedNotice>>>,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        let taken = notice.while_live(|| {
            self.offered.send_modify(|offered| {
                self.claim_counts.lock().unwrap().push(notice.count());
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
        let session = target.session_id.as_str().to_owned();
        let next = self
            .scripts
            .lock()
            .unwrap()
            .get_mut(&session)
            .and_then(VecDeque::pop_front);
        self.ready_calls
            .send_modify(|calls| calls.push(session.clone()));
        let answer = match next {
            Some(ScriptedSession::NotReady(deferred)) => Err(deferred),
            Some(ScriptedSession::Takes(outcome)) => Ok(Some(outcome)),
            Some(ScriptedSession::NeverAnswers) => Ok(None),
            Some(ScriptedSession::StallsReady) => return Box::pin(std::future::pending()),
            None => panic!("session {session} was asked for an unscripted notice"),
        };
        let offered = self.offered.clone();
        let claim_counts = self.claim_counts.clone();
        Box::pin(async move {
            answer.map(|answer| {
                Box::new(ScriptedRun {
                    answer,
                    claim_counts,
                    offered,
                }) as Box<dyn ManagedNoticeRun>
            })
        })
    }
}

pub(super) fn session(name: &str) -> SessionRef {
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

/// A board notice's body with one change, the smallest notice Central writes; cases that need
/// any kept system delivery use it.
pub(super) fn board_notice_body() -> MessageBody {
    MessageBody::Notice {
        items: vec![notice_item(0)],
    }
}

/// A board notice for `target` holding `items`.
pub(super) fn notice_offer(
    message: &str,
    target: &str,
    items: Vec<NoticeItem>,
    clock: &ManualClock,
) -> ValidatedDeliveryOffer {
    let record = MessageRecord {
        message_id: message.parse().unwrap(),
        sender: MessageSender::Central,
        target: session(target),
        body: MessageBody::Notice { items },
        state: MessageState::Queued,
        source: None,
        created_at: clock.utc_now(),
        updated_at: clock.utc_now(),
    };
    ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None).unwrap()
}

/// A board notice for `target` naming one post, numbered by the message's last digits.
pub(super) fn board_offer(
    message: &str,
    target: &str,
    clock: &ManualClock,
) -> ValidatedDeliveryOffer {
    let tail = message
        .rsplit('-')
        .next()
        .and_then(|last| u64::from_str_radix(last, 16).ok())
        .and_then(|value| u8::try_from(value % 256).ok())
        .unwrap();
    notice_offer(message, target, vec![notice_item(tail)], clock)
}

pub(super) fn direct_offer(message: &str, target: &str) -> ValidatedDeliveryOffer {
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

/// The inbox a test keeps offers in before custody starts, as an earlier link turn did.
pub(super) async fn inbox(database: &Path, clock: &Arc<ManualClock>) -> RecipientInbox {
    RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(database).await.unwrap()),
        recipient_session().machine_id,
        Arc::new(KnownRecipient),
        clock.clone(),
    )
}

/// Keeps each offer in the inbox before custody starts, as an earlier link turn did.
pub(super) async fn keep(
    database: &Path,
    clock: &Arc<ManualClock>,
    offers: Vec<ValidatedDeliveryOffer>,
) {
    let mut inbox = inbox(database, clock).await;
    for offer in offers {
        assert_eq!(
            inbox.receive_offer(offer, clock.utc_now()).await.unwrap(),
            InboxOfferResult::Recorded {
                decision: InboxDecision::Accepted
            }
        );
    }
}

pub(super) async fn custody_over(
    database: &Path,
    clock: &Arc<ManualClock>,
    port: Arc<ScriptedNoticePort>,
) -> CustodyLink {
    custody_with_lane(database, clock, port).await.0
}

pub(super) async fn custody_with_lane(
    database: &Path,
    clock: &Arc<ManualClock>,
    port: Arc<ScriptedNoticePort>,
) -> (CustodyLink, Arc<ScriptedBatchLane>) {
    let machine = recipient_session().machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let custody = custody_with_store(
        database,
        lane.clone(),
        clock.clone(),
        clock.clone(),
        machine,
    )
    .await
    .with_notice_port(port);
    (custody, lane)
}

/// A running custody unit. Its caller handle stays open so the worker keeps running.
pub(super) struct RunningCustody {
    _calls: CustodyTaskHandle,
    group: CustodyRunGroup,
    pub(super) events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
}

impl RunningCustody {
    pub(super) fn calls(&self) -> &CustodyTaskHandle {
        &self._calls
    }
}

pub(super) fn start(custody: CustodyLink) -> RunningCustody {
    let (observed, events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(observed)));
    RunningCustody {
        _calls: calls,
        group,
        events,
    }
}

/// Stops custody and returns every failure it reported.
pub(super) async fn stop(running: RunningCustody) -> Vec<String> {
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

pub(super) type Steps = Vec<(String, BoardNoticeHandoff)>;

/// Waits until the stored unfinished board notices satisfy `settled`; a handed notice leaves
/// this view.
pub(super) async fn until_board_steps(database: &Path, settled: impl Fn(&Steps) -> bool) -> Steps {
    let mut store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    super::wait_for_stored_handoff(
        "the stored board-notice handover to settle",
        async || {
            let scan = stored_board_steps(database, &mut store).await;
            assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
            scan.healthy
                .into_iter()
                .map(|row| (row.message_id.as_str().to_owned(), row.handoff))
                .collect::<Steps>()
        },
        settled,
    )
    .await
}

pub(super) fn step(steps: &Steps, message: &str) -> Option<BoardNoticeHandoff> {
    steps
        .iter()
        .find(|(id, _)| id == message)
        .map(|(_, step)| *step)
}

pub(super) fn written(clock: &ManualClock) -> ScriptedSession {
    ScriptedSession::Takes(NoticeWriteOutcome::Written {
        taken_at: clock.utc_now(),
    })
}

pub(super) fn board_text(changes: usize) -> String {
    let noun = if changes == 1 { "change" } else { "changes" };
    format!(
        "You have {changes} new board {noun} in workspace {WORKSPACE}. Read them with inbox_fetch."
    )
}

/// A fresh manual clock twenty seconds before the first mark.
pub(super) fn before_first_mark() -> Arc<ManualClock> {
    manual_clock(MARK_MS - 20_000)
}

#[expect(
    clippy::unwrap_used,
    reason = "The O2 baseline case corrupts one disposable SQLite inbox row to verify isolation."
)]
pub(super) fn corrupt_board_notice_row(database: &Path, message_id: &str) {
    let sql = format!(
        "UPDATE inbox_messages SET delivery_state_json = '{{' WHERE message_id = '{message_id}';"
    );
    let output = std::process::Command::new("sqlite3")
        .arg("-batch")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg(database)
        .arg(&sql)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "fixture SQLite failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "The fault isolation fixture must fail on any store error."
)]
pub(super) async fn until_healthy_board_steps(
    database: &Path,
    expected_corrupt: usize,
    settled: impl Fn(&Steps) -> bool,
) -> (Steps, Vec<String>) {
    let mut store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    super::wait_for_stored_handoff(
        &format!("healthy board notices to settle with {expected_corrupt} corrupt rows"),
        async || {
            let scan = stored_board_steps(database, &mut store).await;
            let corrupt: Vec<String> = scan
                .corrupt_rows
                .iter()
                .map(|row| row.key.clone())
                .collect();
            let steps: Steps = scan
                .healthy
                .into_iter()
                .map(|row| (row.message_id.as_str().to_owned(), row.handoff))
                .collect();
            (steps, corrupt)
        },
        |(steps, corrupt)| corrupt.len() == expected_corrupt && settled(steps),
    )
    .await
}

#[expect(
    clippy::unwrap_used,
    reason = "A failed fixture read must fail the test"
)]
async fn stored_board_steps(
    database: &Path,
    store: &mut InboxStore,
) -> switchboard_machine_core_store::StoreScan<
    Vec<switchboard_machine_core_store::BoardNoticeHandoffRow>,
> {
    // NotKnown must remain observable here even though it no longer belongs in the active scan.
    let output = std::process::Command::new("sqlite3")
        .args(["-batch", "-cmd", ".timeout 5000"])
        .arg(database)
        .arg("SELECT message_id FROM inbox_messages ORDER BY created_at,message_id")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let ids: Vec<_> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|id| id.parse().unwrap())
        .collect();
    let mut scan = store.load_board_notice_handoffs_by_ids(&ids).await.unwrap();
    scan.healthy
        .retain(|row| row.handoff != BoardNoticeHandoff::Handed);
    scan
}
