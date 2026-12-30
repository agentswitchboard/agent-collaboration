//! Findings 3 & 6 tests:
//! - Finding 3: When another round (e.g. a held-open notice round) owns `SocketApprovalRounds`,
//!   ending recovery waits for its queued page to finish before reading the next page, so the
//!   round owner never holds more than one page (8 endings) in memory across 200 large owed
//!   endings — both when the notice round finishes and when the socket is lost while waiting.
//! - Finding 6: Combined recovery (`recover_round(machine, Some(run), true)`) delivers parent
//!   notices in the first round alongside page 1 of endings rather than waiting behind hundreds
//!   of owed endings.

use std::{
    collections::BTreeSet,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, HolderEnding, PrivateEnding, QuestionAnswer,
    QuestionAnswerValue, RegisterRunReply, RouterRunId,
};
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeReply},
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_approvals::CommittedApprovalNotice;
use fleet_rpc::{CallFailure, Envelope};
use tokio::sync::Notify;
use workspace_ids::ApprovalRequestId;

use super::paged_recovery_tests::{SeedOwedSpec, StoreTx, seed_owed_endings_in_one_loan};
use crate::{
    ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall, ApprovalTry, EndingSendOutcome,
    NoticeAnswer, SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalLinkApplication, HolderApplied, HolderCommand, HolderReply},
    composition_test_store::{CompositionStore, CountingIds, FixedClock},
};

#[derive(Clone, Debug, Eq, PartialEq)]
enum DeliveryEvent {
    Notice(ApprovalRequestId),
    Ending(ApprovalRequestId),
}

struct BackpressureTransport {
    machine: ValidatedMachineConnection,
    socket: Mutex<Option<Arc<SocketApprovalRounds>>>,
    hold_notices: AtomicBool,
    fail_held_notice: Arc<AtomicBool>,
    notice_entered: Arc<Notify>,
    release_notices: Arc<Notify>,
    events: Arc<Mutex<Vec<DeliveryEvent>>>,
    large_answer_lengths: Arc<Mutex<Vec<usize>>>,
}

impl BackpressureTransport {
    fn new(machine: ValidatedMachineConnection, hold_notices: bool) -> Self {
        Self {
            machine,
            socket: Mutex::new(Some(Arc::new(SocketApprovalRounds::default()))),
            hold_notices: AtomicBool::new(hold_notices),
            fail_held_notice: Arc::new(AtomicBool::new(false)),
            notice_entered: Arc::new(Notify::new()),
            release_notices: Arc::new(Notify::new()),
            events: Arc::new(Mutex::new(Vec::new())),
            large_answer_lengths: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn current_socket(&self) -> Option<Arc<SocketApprovalRounds>> {
        self.socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn drop_socket_and_fail_notice(&self) {
        self.fail_held_notice.store(true, Ordering::SeqCst);
        *self.socket.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.release_notices.notify_one();
    }

    fn reconnect(&self) -> Arc<SocketApprovalRounds> {
        self.hold_notices.store(false, Ordering::SeqCst);
        self.fail_held_notice.store(false, Ordering::SeqCst);
        let fresh = Arc::new(SocketApprovalRounds::default());
        *self.socket.lock().unwrap_or_else(PoisonError::into_inner) = Some(fresh.clone());
        fresh
    }

    fn delivered_endings(&self) -> Vec<ApprovalRequestId> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(|event| match event {
                DeliveryEvent::Ending(id) => Some(id.clone()),
                DeliveryEvent::Notice(_) => None,
            })
            .collect()
    }

    fn events(&self) -> Vec<DeliveryEvent> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn large_lengths(&self) -> Vec<usize> {
        self.large_answer_lengths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ApprovalDeliveryTransport for BackpressureTransport {
    fn observe(&self, _observation: fleet_contracts::CentralObservation) {}

    fn rounds_for(
        &self,
        _address: &MacCallAddress,
        _first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.current_socket()
    }

    fn rounds_for_machine(
        &self,
        _machine: &ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.current_socket()
    }

    fn wait_for_retry(&self) -> LinkCallCompletion {
        Box::pin(async {})
    }

    fn offer_notice(
        &self,
        notice: CommittedApprovalNotice,
        _attempt: ApprovalTry,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalMacCall<NoticeAnswer>, CallFailure>> + Send>>
    {
        let (_, _, request_id) = notice.into_destination();
        let hold = self.hold_notices.load(Ordering::SeqCst);
        let notice_entered = self.notice_entered.clone();
        let release_notices = self.release_notices.clone();
        let fail_held_notice = self.fail_held_notice.clone();
        let events = self.events.clone();
        Box::pin(async move {
            if hold {
                notice_entered.notify_one();
                release_notices.notified().await;
            }
            if fail_held_notice.load(Ordering::SeqCst) {
                return Err(CallFailure::AnswerLost);
            }
            events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(DeliveryEvent::Notice(request_id));
            Ok(ApprovalMacCall::Attempted(Ok(
                ApprovalNoticeReply::Received {},
            )))
        })
    }

    fn select(
        &self,
        target: ApprovalHolderTarget,
        request_id: ApprovalRequestId,
        _attempt: ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>
                + Send,
        >,
    > {
        let live = self.current_socket().is_some();
        let machine = self.machine.clone();
        let machine_for_select = self.machine.clone();
        let events = self.events.clone();
        let large_answer_lengths = self.large_answer_lengths.clone();
        Box::pin(async move {
            if !live {
                return Err(CallFailure::NeverReached);
            }
            let send = Box::new(move |request: Box<DeliverEndingRequest>| {
                Box::pin(async move {
                    if let PrivateEnding::ProviderQuestion {
                        ending:
                            HolderEnding::Decided {
                                answer: QuestionAnswer::Answered { fields },
                                ..
                            },
                    } = request.ending()
                        && let [field] = fields.as_slice()
                        && let QuestionAnswerValue::Text { value } = &field.value
                    {
                        large_answer_lengths
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(value.len());
                    }
                    events
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(DeliveryEvent::Ending(request_id));
                    Ok(EndingSendOutcome::Replied(TypedCallResult::Answered {
                        reply: Envelope {
                            target,
                            body: DeliverEndingReply::Received {},
                        },
                    }))
                })
                    as Pin<Box<dyn Future<Output = Result<EndingSendOutcome, CallFailure>> + Send>>
            });
            let apply_answer = Box::new(move |apply: crate::ApplyEndingAnswer| apply(machine));
            let finish =
                Box::new(|_outcome: ApprovalAttemptEnd| Box::pin(async {}) as LinkCallCompletion);
            Ok(ApprovalMacCall::Attempted(SelectedApprovalSocket {
                finish,
                machine: machine_for_select,
                ended: Box::pin(std::future::pending()),
                apply_answer,
                send,
            }))
        })
    }

    fn reclaim_mac_call(
        &self,
        _address: MacCallAddress,
        _item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        Box::pin(async {})
    }
}

async fn setup_fixture(
    tag: &str,
    total_endings: usize,
    large_count: usize,
    large_bytes: usize,
    waiting_notices: usize,
) -> (
    Arc<CompositionStore>,
    ValidatedMachineConnection,
    RouterRunId,
    ApprovalLinkApplication<StoreTx>,
    BTreeSet<ApprovalRequestId>,
) {
    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    let (parent_id, parent_secret) = store
        .register_session(&machine, &format!("parent-{tag}"), 1, 1_000)
        .await;
    let (child_id, _) = store
        .register_delegate_session(
            &machine,
            &format!("child-{tag}"),
            &parent_id,
            parent_secret.clone(),
            2,
            1_100,
        )
        .await;
    let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b201".parse().unwrap();
    let app = ApprovalLinkApplication {
        live_changes: Arc::default(),
        transactions: Arc::new(StoreTx {
            store: Arc::clone(&store),
        }),
        clock: Arc::new(FixedClock(2_000)),
        ids: Arc::new(CountingIds::default()),
    };
    let registered = app
        .apply_holder(machine.clone(), run.clone(), HolderCommand::Register)
        .await
        .unwrap();
    assert!(matches!(
        registered,
        HolderApplied::Answer {
            reply: HolderReply::Register(RegisterRunReply::Registered {}),
            ..
        }
    ));
    let large_ids = seed_owed_endings_in_one_loan(
        &store,
        SeedOwedSpec {
            machine: machine.clone(),
            run: run.clone(),
            parent: parent_id,
            secret: parent_secret,
            child: child_id,
            total: total_endings,
            large_count,
            large_bytes,
            waiting_notices,
        },
    )
    .await;
    (store, machine, run, app, large_ids)
}

#[tokio::test]
async fn held_notice_round_caps_queued_endings_to_one_page_and_delivers_all_200_once() {
    const TOTAL: usize = 200;
    const LARGE_COUNT: usize = 16;
    const LARGE_BYTES: usize = 100 * 1024;

    let (store, machine, run, app, large_ids) =
        setup_fixture("f3-hold", TOTAL, LARGE_COUNT, LARGE_BYTES, 1).await;
    let transport = Arc::new(BackpressureTransport::new(machine.clone(), true));
    let socket = transport.current_socket().unwrap();
    let delivery = ApprovalDelivery {
        application: app,
        transport: transport.clone(),
    };

    let notice_task = tokio::spawn(
        delivery
            .clone()
            .recover_notices_after_announcement(machine.clone()),
    );
    transport.notice_entered.notified().await;

    let ending_task =
        tokio::spawn(delivery.recover_round(machine.clone(), Some(run.clone()), false));

    // The second recovery caller sets `recovery_due` and returns immediately without waiting
    // or reading page 1 while the notice round owns the socket.
    ending_task.await.unwrap();
    assert!(
        socket.has_recovery_due(),
        "recovery_due must be marked while the notice round owns the socket"
    );
    assert_eq!(
        socket.current_held_endings(),
        0,
        "no endings may be read into memory while the notice round is still active"
    );
    assert_eq!(socket.peak_recovery_runs(), 1);

    transport.release_notices.notify_one();
    notice_task.await.unwrap();

    assert!(
        socket.peak_held_endings() <= 8,
        "round owner held {} endings, exceeding one page of 8",
        socket.peak_held_endings()
    );
    assert_eq!(socket.peak_recovery_runs(), 1);
    let delivered = transport.delivered_endings();
    assert_eq!(delivered.len(), TOTAL);
    let unique: BTreeSet<_> = delivered.iter().cloned().collect();
    assert_eq!(unique.len(), TOTAL);
    for id in &large_ids {
        assert!(unique.contains(id));
    }
    assert_eq!(transport.large_lengths(), vec![LARGE_BYTES; LARGE_COUNT]);
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
}

#[tokio::test]
async fn socket_lost_while_waiting_behind_notice_round_stops_without_reading_next_page() {
    const TOTAL: usize = 200;
    const LARGE_COUNT: usize = 16;
    const LARGE_BYTES: usize = 100 * 1024;

    let (store, machine, run, app, large_ids) =
        setup_fixture("f3-drop", TOTAL, LARGE_COUNT, LARGE_BYTES, 1).await;
    let transport = Arc::new(BackpressureTransport::new(machine.clone(), true));
    let first_socket = transport.current_socket().unwrap();
    let delivery = ApprovalDelivery {
        application: app,
        transport: transport.clone(),
    };

    let notice_task = tokio::spawn(
        delivery
            .clone()
            .recover_notices_after_announcement(machine.clone()),
    );
    transport.notice_entered.notified().await;

    let ending_task = tokio::spawn(delivery.clone().recover_round(
        machine.clone(),
        Some(run.clone()),
        false,
    ));
    ending_task.await.unwrap();
    assert!(first_socket.has_recovery_due());
    assert_eq!(first_socket.current_held_endings(), 0);
    assert_eq!(first_socket.peak_recovery_runs(), 1);

    // Drop the socket while the notice round is active; the recovery_due mark dies with it.
    transport.drop_socket_and_fail_notice();
    notice_task.await.unwrap();

    assert!(!first_socket.has_recovery_due());
    assert_eq!(first_socket.peak_held_endings(), 0);
    assert_eq!(first_socket.peak_recovery_runs(), 1);
    assert!(
        transport.delivered_endings().is_empty(),
        "no endings should be delivered after socket loss"
    );
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        i64::try_from(TOTAL).unwrap()
    );

    // Reconnect on a fresh socket and verify all 200 owed endings arrive once.
    let second_socket = transport.reconnect();
    delivery
        .recover_round(machine.clone(), Some(run.clone()), false)
        .await;
    assert!(second_socket.peak_held_endings() <= 8);
    assert_eq!(second_socket.peak_recovery_runs(), 1);
    let delivered = transport.delivered_endings();
    assert_eq!(delivered.len(), TOTAL);
    let unique: BTreeSet<_> = delivered.iter().cloned().collect();
    assert_eq!(unique.len(), TOTAL);
    for id in &large_ids {
        assert!(unique.contains(id));
    }
    assert_eq!(transport.large_lengths(), vec![LARGE_BYTES; LARGE_COUNT]);
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
}

#[tokio::test]
async fn combined_recovery_delivers_notices_in_first_round_before_later_ending_pages() {
    const TOTAL: usize = 200;
    const NOTICES: usize = 4;

    let (store, machine, run, app, _) = setup_fixture("f6-notices", TOTAL, 0, 0, NOTICES).await;
    let transport = Arc::new(BackpressureTransport::new(machine.clone(), false));
    let socket = transport.current_socket().unwrap();
    let delivery = ApprovalDelivery {
        application: app,
        transport: transport.clone(),
    };

    delivery
        .recover_round(machine.clone(), Some(run.clone()), true)
        .await;

    assert!(socket.peak_held_endings() <= 8);
    assert_eq!(socket.peak_recovery_runs(), 1);
    let events = transport.events();
    let first_round_notices = events
        .iter()
        .take(8 + NOTICES)
        .filter(|event| matches!(event, DeliveryEvent::Notice(_)))
        .count();
    assert_eq!(
        first_round_notices, NOTICES,
        "all {NOTICES} notices must be delivered in round 1 (first 12 events) before page 2 of endings"
    );
    let delivered = transport.delivered_endings();
    assert_eq!(delivered.len(), TOTAL);
    let unique: BTreeSet<_> = delivered.iter().cloned().collect();
    assert_eq!(unique.len(), TOTAL);
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
}
