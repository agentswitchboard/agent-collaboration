//! Proof 5: `ApprovalDelivery::recover_round` pages 1,000 owed endings (including large
//! ~100 KiB `ProviderQuestion` answers) in separate 8-row transactions, holds at most one
//! page at once, stops immediately when the link drops after page 3 (24 offers), and delivers
//! the remaining 976 exactly once on reconnect.

use std::{
    collections::BTreeSet,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{
    Answer, ApprovalOffer, DecideApprovalAsSessionRequest, DeliverEndingReply,
    DeliverEndingRequest, Description, HolderEnding, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, PrivateEnding, ProviderHolder, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionFieldId, QuestionFields,
    QuestionOffer, Raise, RegisterRunReply, RouterRunId, Title,
};
use central_engine_model::{Context, EngineTime};
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, TypedCallResult, approval_rpc::ApprovalHolderTarget,
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_actor_identity::SessionService;
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalHolderAdmission,
    CallerOfferCompatibility, CommittedApprovalNotice, SessionDecisionApply,
    complete_approval_commit,
};
use fleet_identity_protocol::{PresentedSessionSecret, SessionSecret};
use fleet_rpc::{CallFailure, Envelope};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RequestId};

use crate::{
    ApprovalAlarmPublication, ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall,
    ApprovalMacCallSkip, ApprovalTransactionFailure, ApprovalTransactionFuture, ApprovalTry,
    CommittedApprovalApply, EndingSendOutcome, NoticeAnswer, OrganizationApprovalTransactions,
    SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{
        ApprovalApplyingClock, ApprovalApplyingIds, ApprovalLinkApplication, HolderApplied,
        HolderCommand, HolderReply,
    },
    composition_test_store::{CompositionStore, CountingIds, FixedClock, TestLoan},
};

pub(super) struct StoreTx {
    pub(super) store: Arc<CompositionStore>,
}

impl OrganizationApprovalTransactions for StoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply_approval<Output: Send + 'static>(
        &self,
        _organization: fleet_identity_protocol::OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> impl Future<Output = Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure>> + Send
    {
        let store = Arc::clone(&self.store);
        async move {
            let mut loan = store.loan().await;
            let output = apply(&mut loan)
                .await
                .map_err(ApprovalTransactionFailure::RolledBack)?;
            loan.commit().await;
            Ok(CommittedApprovalApply {
                output,
                publication_failure: None,
            })
        }
    }
}

struct PageTrackingTransport {
    machine: ValidatedMachineConnection,
    socket: Mutex<Option<Arc<SocketApprovalRounds>>>,
    drop_after_offers: usize,
    delivered: Arc<Mutex<Vec<ApprovalRequestId>>>,
    large_answer_lengths: Arc<Mutex<Vec<usize>>>,
    active_offers: Arc<AtomicUsize>,
    max_offers_in_flight: Arc<AtomicUsize>,
    dropped: AtomicBool,
}

impl PageTrackingTransport {
    fn new(machine: ValidatedMachineConnection, drop_after_offers: usize) -> Self {
        Self {
            machine,
            socket: Mutex::new(Some(Arc::new(SocketApprovalRounds::default()))),
            drop_after_offers,
            delivered: Arc::new(Mutex::new(Vec::new())),
            large_answer_lengths: Arc::new(Mutex::new(Vec::new())),
            active_offers: Arc::new(AtomicUsize::new(0)),
            max_offers_in_flight: Arc::new(AtomicUsize::new(0)),
            dropped: AtomicBool::new(false),
        }
    }

    fn reconnect(&self) {
        self.dropped.store(false, Ordering::SeqCst);
        *self.socket.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Arc::new(SocketApprovalRounds::default()));
    }

    fn delivered_ids(&self) -> Vec<ApprovalRequestId> {
        self.delivered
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

impl ApprovalDeliveryTransport for PageTrackingTransport {
    fn observe(&self, _observation: fleet_contracts::CentralObservation) {}

    fn rounds_for(
        &self,
        _address: &MacCallAddress,
        _first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn rounds_for_machine(
        &self,
        _machine: &ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn wait_for_retry(&self) -> LinkCallCompletion {
        Box::pin(async {})
    }

    fn offer_notice(
        &self,
        _notice: CommittedApprovalNotice,
        _attempt: ApprovalTry,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalMacCall<NoticeAnswer>, CallFailure>> + Send>>
    {
        Box::pin(async { Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded)) })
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
        if self.dropped.load(Ordering::SeqCst) {
            return Box::pin(async {
                Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded))
            });
        }
        let active = self.active_offers.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_offers_in_flight
            .fetch_max(active, Ordering::SeqCst);
        let delivered_len = {
            let mut list = self
                .delivered
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            list.push(request_id);
            list.len()
        };
        if self.drop_after_offers > 0 && delivered_len == self.drop_after_offers {
            self.dropped.store(true, Ordering::SeqCst);
            *self.socket.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        let machine = self.machine.clone();
        let large_lengths = Arc::clone(&self.large_answer_lengths);
        let active_offers = Arc::clone(&self.active_offers);

        Box::pin(async move {
            let target_reply = target.clone();
            Ok(ApprovalMacCall::Attempted(SelectedApprovalSocket {
                machine: machine.clone(),
                ended: Box::pin(std::future::pending()),
                send: Box::new(move |request: Box<DeliverEndingRequest>| {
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
                            large_lengths
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .push(value.len());
                        }
                        let reply = Envelope {
                            target: target_reply,
                            body: DeliverEndingReply::Received {},
                        };
                        Ok(EndingSendOutcome::Replied(TypedCallResult::Answered {
                            reply,
                        }))
                    })
                }),
                apply_answer: Box::new(move |apply| apply(machine)),
                finish: Box::new(move |_end: ApprovalAttemptEnd| {
                    active_offers.fetch_sub(1, Ordering::SeqCst);
                    Box::pin(async {})
                }),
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

#[tokio::test]
async fn recover_round_pages_1000_owed_endings_survives_link_loss_after_third_page_and_bounds_held_page()
 {
    const TOTAL: usize = 1_000;
    const LARGE_COUNT: usize = 16;
    const LARGE_BYTES: usize = 100 * 1024;
    const DROP_AFTER_THREE_PAGES: usize = 3 * 8; // 24

    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    let (parent_id, parent_secret) = store
        .register_session(&machine, "parent-p5", 1, 1_000)
        .await;
    let (child_id, _) = store
        .register_delegate_session(
            &machine,
            "child-p5",
            &parent_id,
            parent_secret.clone(),
            2,
            1_100,
        )
        .await;
    let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b101".parse().unwrap();

    let transactions = Arc::new(StoreTx {
        store: Arc::clone(&store),
    });
    let app = ApprovalLinkApplication {
        live_changes: Arc::default(),
        transactions,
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

    // Seed all 1,000 genuine owed endings (16 ~100 KiB ProviderQuestions + 984 small
    // ProviderApprovals) through the real production applying store in one setup transaction.
    let large_ids = seed_owed_endings_in_one_loan(
        &store,
        SeedOwedSpec {
            machine: machine.clone(),
            run: run.clone(),
            parent: parent_id.clone(),
            secret: parent_secret,
            child: child_id.clone(),
            total: TOTAL,
            large_count: LARGE_COUNT,
            large_bytes: LARGE_BYTES,
            waiting_notices: 0,
        },
    )
    .await;
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        i64::try_from(TOTAL).unwrap()
    );

    // First reconnect: link drops right after the 3rd page (24 offers).
    let transport = Arc::new(PageTrackingTransport::new(
        machine.clone(),
        DROP_AFTER_THREE_PAGES,
    ));
    let first_socket = transport
        .socket
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap();
    let delivery = ApprovalDelivery {
        application: app.clone(),
        transport: transport.clone(),
    };
    delivery
        .clone()
        .recover_round(machine.clone(), Some(run.clone()), false)
        .await;

    let first_leg = transport.delivered_ids();
    assert_eq!(
        first_leg.len(),
        DROP_AFTER_THREE_PAGES,
        "link loss after page 3 must stop recovery before page 4"
    );
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        i64::try_from(TOTAL - DROP_AFTER_THREE_PAGES).unwrap()
    );
    assert!(
        transport.max_offers_in_flight.load(Ordering::SeqCst) <= 8,
        "in-flight offers exceeded one page"
    );
    assert!(
        first_socket.peak_held_endings() <= 8,
        "round owner held more than one page of endings"
    );
    assert_eq!(first_socket.peak_recovery_runs(), 1);

    // Second reconnect: fresh socket finishes the remaining 976 owed endings.
    transport.reconnect();
    let second_socket = transport
        .socket
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap();
    delivery
        .clone()
        .recover_round(machine.clone(), Some(run.clone()), false)
        .await;
    assert!(
        second_socket.peak_held_endings() <= 8,
        "round owner held more than one page of endings on reconnect"
    );
    assert_eq!(second_socket.peak_recovery_runs(), 1);

    let all_delivered = transport.delivered_ids();
    assert_eq!(all_delivered.len(), TOTAL);
    let unique: BTreeSet<_> = all_delivered.iter().cloned().collect();
    assert_eq!(
        unique.len(),
        TOTAL,
        "every owed ending must be offered exactly once across the reconnect"
    );
    for large_id in &large_ids {
        assert!(unique.contains(large_id));
    }
    assert_eq!(transport.large_lengths(), vec![LARGE_BYTES; LARGE_COUNT]);
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
    assert_eq!(
        store
            .count(
                "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
            )
            .await,
        i64::try_from(TOTAL).unwrap()
    );
}

pub(super) struct SeedOwedSpec {
    pub(super) machine: ValidatedMachineConnection,
    pub(super) run: RouterRunId,
    pub(super) parent: CentralSessionId,
    pub(super) secret: SessionSecret,
    pub(super) child: CentralSessionId,
    pub(super) total: usize,
    pub(super) large_count: usize,
    pub(super) large_bytes: usize,
    pub(super) waiting_notices: usize,
}

pub(super) async fn seed_owed_endings_in_one_loan(
    store: &CompositionStore,
    spec: SeedOwedSpec,
) -> BTreeSet<ApprovalRequestId> {
    let mut loan = store.loan().await;
    let (_, ids) = complete_approval_commit(SeedOwedLoan {
        loan: &mut loan,
        spec,
    })
    .await
    .unwrap();
    loan.commit().await;
    ids.into_iter().collect()
}

struct SeedOwedLoan<'a> {
    loan: &'a mut crate::composition_test_store::TestLoan,
    spec: SeedOwedSpec,
}

impl<'a> fleet_approvals::ApprovalCommitOwner<Vec<ApprovalRequestId>> for SeedOwedLoan<'a> {
    type Error = fleet_approvals::ApprovalApplyFailure;
    type Commit = Pin<Box<dyn Future<Output = Result<Vec<ApprovalRequestId>, Self::Error>> + 'a>>;

    fn apply_and_commit(self, scope: fleet_approvals::ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let spec = self.spec;
            let ids = CountingIds::default();
            let mut session_ids = ApprovalApplyingIds(&ids);
            let mut session_ctx = Context {
                now: EngineTime::from_timestamp_millis(3_000).unwrap(),
                ids: &mut session_ids,
            };
            let admitted = SessionService::in_transaction(self.loan)
                .authenticate_live_session(
                    &spec.machine,
                    &spec.parent,
                    &PresentedSessionSecret::Secret {
                        secret: spec.secret,
                    },
                    &mut session_ctx,
                )
                .await?
                .expect("parent session must authenticate");
            let clock =
                ApprovalApplyingClock(fleet_runtime_ports::SyncTime::from_unix_millis(3_000));
            let mut row_ids = ApprovalApplyingIds(&ids);
            let mut store = ApprovalApplyingStore::new(
                &scope,
                self.loan,
                &ActorApprovalSessionFacts,
                &clock,
                &mut row_ids,
            );
            let holder = ApprovalHolderAdmission::for_connection(&spec.machine, spec.run.clone());
            let large_text = "Q".repeat(spec.large_bytes);
            let mut large_ids = Vec::with_capacity(spec.large_count);
            for ordinal in 1..=u16::try_from(spec.total).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000000{ordinal:04x}")
                        .parse()
                        .unwrap();
                let is_large = usize::from(ordinal) <= spec.large_count;
                let raise = if is_large {
                    large_ids.push(req_id.clone());
                    Raise::ProviderQuestion {
                        request_id: req_id.clone(),
                        holder: ProviderHolder {
                            session_id: spec.child.clone(),
                            router_run: spec.run.clone(),
                        },
                        offer: QuestionOffer::new(
                            Description::new("Large question").unwrap(),
                            QuestionFields::new(vec![QuestionField::Text {
                                field_id: QuestionFieldId::new(1).unwrap(),
                                label: Label::new("Answer").unwrap(),
                                description: None,
                                required: true,
                            }])
                            .unwrap(),
                        )
                        .unwrap(),
                    }
                } else {
                    Raise::ProviderApproval {
                        request_id: req_id.clone(),
                        holder: ProviderHolder {
                            session_id: spec.child.clone(),
                            router_run: spec.run.clone(),
                        },
                        offer: ApprovalOffer::new(
                            Title::new("Small approval").unwrap(),
                            None,
                            None,
                            OfferedOptions::new(vec![OfferedOption {
                                id: OfferedOptionId::new(1).unwrap(),
                                label: Label::new("Allow").unwrap(),
                                effect: OptionEffect::Allow,
                                lasts: OptionLifetime::ThisRequest {},
                            }])
                            .unwrap(),
                        )
                        .unwrap(),
                    }
                };
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
                let op_id: RequestId = format!("019ac19f-aa00-7000-8000-00000001{ordinal:04x}")
                    .parse()
                    .unwrap();
                let value = if is_large {
                    Answer::Question {
                        answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
                            field_id: QuestionFieldId::new(1).unwrap(),
                            value: QuestionAnswerValue::Text {
                                value: large_text.clone(),
                            },
                        }])
                        .unwrap(),
                    }
                } else {
                    Answer::Approval {
                        option_id: OfferedOptionId::new(1).unwrap(),
                    }
                };
                let applied = store
                    .decide_as_session(
                        &admitted,
                        DecideApprovalAsSessionRequest {
                            request_id: req_id,
                            operation_id: op_id,
                            value,
                        },
                        CallerOfferCompatibility::Full,
                    )
                    .await?;
                assert!(
                    matches!(applied, SessionDecisionApply::Reply(_)),
                    "parent decision must be accepted"
                );
            }
            for notice_ordinal in 1..=u16::try_from(spec.waiting_notices).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000002{notice_ordinal:04x}")
                        .parse()
                        .unwrap();
                let raise = Raise::ProviderApproval {
                    request_id: req_id,
                    holder: ProviderHolder {
                        session_id: spec.child.clone(),
                        router_run: spec.run.clone(),
                    },
                    offer: ApprovalOffer::new(
                        Title::new("Owed parent notice").unwrap(),
                        None,
                        None,
                        OfferedOptions::new(vec![OfferedOption {
                            id: OfferedOptionId::new(1).unwrap(),
                            label: Label::new("Allow").unwrap(),
                            effect: OptionEffect::Allow,
                            lasts: OptionLifetime::ThisRequest {},
                        }])
                        .unwrap(),
                    )
                    .unwrap(),
                };
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
            }
            let _ = store.finish_effects();
            Ok(large_ids)
        })
    }
}
