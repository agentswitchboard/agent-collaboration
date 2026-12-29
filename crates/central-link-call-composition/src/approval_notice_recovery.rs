//! Re-offer unread approvals after the destination machine reconnects.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use approval_request_protocol::RouterRunId;
use central_link_protocol::{
    MacCallAddress,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeEnvelope},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    LinkCallCompletion, ValidatedMachineConnection, recheck_lent_link_authority,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalCommitScope, ApprovalEndingCursor, ApprovalEnrollment,
    ApprovalNoticeCursor, ApprovalNoticeRecovery, ApprovalSession, ApprovalStoreTransaction,
    CommittedApprovalNotice, CommittedApprovalOffer, PendingApprovalEffects,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, IdSource};
use futures_util::{
    future::join,
    stream::{self, StreamExt},
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFuture, OrganizationApprovalTransactions,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{
        ApprovalApplyingClock, ApprovalApplyingIds, ApprovalStore, HolderApplied, HolderCommand,
        HolderReply,
    },
    approval_round::{ApprovalTry, Offer, SocketApprovalRounds},
    approval_round_offers::{OPEN_OFFERS, OfferOutcome},
    approval_transaction::commit_approval,
};

#[derive(Clone, Copy, Debug, Default)]
struct StreamPassOutcome {
    needs_retry: bool,
    ledger_full: bool,
    delivered_any: bool,
}

impl<Transactions, Db> ApprovalDelivery<Transactions>
where
    Transactions: OrganizationApprovalTransactions,
    for<'connection> Transactions::Transaction<'connection>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(crate) async fn ending_is_owed(
        &self,
        holder: &central_link_protocol::approval_rpc::ApprovalHolderTarget,
        request: &workspace_ids::ApprovalRequestId,
    ) -> Result<bool, StoreFailure> {
        let scope = fleet_approvals::ApprovalHolderScope {
            organization_id: holder.organization_id.clone(),
            run: fleet_approvals::ApprovalRun {
                enrollment: ApprovalEnrollment {
                    machine_id: holder.machine_id.clone(),
                    enrollment_id: holder.enrollment_id.clone(),
                },
                router_run: holder.router_run.clone(),
            },
        };
        let request = request.clone();
        let clock = self.application.clock.clone();
        let ids = self.application.ids.clone();
        let (_, owed) = commit_approval(
            self.application.transactions.clone(),
            scope.organization_id.clone(),
            ApprovalAlarmPublication::WithCommit,
            move |loan, commit| {
                Box::pin(async move {
                    let time =
                        fleet_approvals::ApprovalApplyingTime::read(loan, clock.now()).await?;
                    let clock = ApprovalApplyingClock(time.now());
                    let mut ids = ApprovalApplyingIds(ids.as_ref());
                    Ok(ApprovalStore::new(
                        &commit,
                        loan,
                        &ActorApprovalSessionFacts,
                        &clock,
                        &mut ids,
                    )
                    .holder_ending_is_owed(&scope, &request)
                    .await?)
                })
            },
        )
        .await
        .map_err(|failure| match failure {
            crate::ApprovalTransactionFailure::Store(failure)
            | crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Store(
                failure,
            ))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Store(failure),
            ) => failure,
            crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Wiring(_))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Lifecycle(_)
                | fleet_approvals::ApprovalApplyFailure::GuardChanged,
            ) => StoreFailure::Unavailable,
        })?;
        Ok(owed)
    }

    pub(crate) async fn notice_deadline(
        &self,
        notice: &ApprovalNoticeEnvelope,
    ) -> Result<Option<central_engine_model::EngineTime>, StoreFailure> {
        let clock = self.application.clock.clone();
        let ids = self.application.ids.clone();
        let notice = notice.clone();
        let (_, deadline) = commit_approval(
            self.application.transactions.clone(),
            notice.target.organization_id.clone(),
            ApprovalAlarmPublication::WithCommit,
            move |loan, scope| {
                Box::pin(async move {
                    let time =
                        fleet_approvals::ApprovalApplyingTime::read(loan, clock.now()).await?;
                    let clock = ApprovalApplyingClock(time.now());
                    let mut ids = ApprovalApplyingIds(ids.as_ref());
                    let target = notice.target;
                    let session = ApprovalSession {
                        enrollment: ApprovalEnrollment {
                            machine_id: target.machine_id,
                            enrollment_id: target.enrollment_id,
                        },
                        session_id: target.session_id,
                    };
                    ApprovalStore::new(&scope, loan, &ActorApprovalSessionFacts, &clock, &mut ids)
                        .owed_notice_deadline(
                            &target.organization_id,
                            &session,
                            &notice.body.request_id,
                        )
                        .await
                })
            },
        )
        .await
        .map_err(|failure| match failure {
            crate::ApprovalTransactionFailure::Store(failure)
            | crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Store(
                failure,
            ))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Store(failure),
            ) => failure,
            crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Wiring(_))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Lifecycle(_)
                | fleet_approvals::ApprovalApplyFailure::GuardChanged,
            ) => StoreFailure::Unavailable,
        })?;
        Ok(deadline)
    }

    pub(crate) fn recover_round(
        self,
        machine: ValidatedMachineConnection,
        run: Option<approval_request_protocol::RouterRunId>,
        notices: bool,
    ) -> LinkCallCompletion {
        Box::pin(async move {
            let delivery = self;
            let Some(socket) = delivery.transport.rounds_for_machine(&machine) else {
                return;
            };
            let Some((mut run_owner, mut current)) =
                socket.try_begin_recovery(crate::approval_round::RecoveryDemand::new(run, notices))
            else {
                return;
            };
            loop {
                #[cfg(feature = "test-support")]
                let has_run = current.run.is_some();
                #[cfg(feature = "test-support")]
                if has_run {
                    delivery
                        .transport
                        .fixture_mac_delivery_event(
                            crate::approval_round::FixtureMacDeliveryEvent::MacEndingRecoveryStarted,
                        )
                        .await;
                }
                let (endings, notices) = delivery
                    .run_recovery_pass(
                        &machine,
                        &socket,
                        current.run.as_ref(),
                        current.notices,
                        ApprovalTry::Recovery,
                    )
                    .await;
                let ledger_full = endings.ledger_full || notices.ledger_full;
                let delivered_any = endings.delivered_any || notices.delivered_any;
                let retry_run = endings.needs_retry.then_some(current.run).flatten();
                let retry_notices = notices.needs_retry;
                if !ledger_full && (retry_run.is_some() || retry_notices) {
                    let still_live = delivery
                        .transport
                        .rounds_for_machine(&machine)
                        .is_some_and(|active| Arc::ptr_eq(&active, &socket));
                    if still_live {
                        delivery.transport.wait_for_retry().await;
                        let still_live = delivery
                            .transport
                            .rounds_for_machine(&machine)
                            .is_some_and(|active| Arc::ptr_eq(&active, &socket));
                        if still_live {
                            let _ = delivery
                                .run_recovery_pass(
                                    &machine,
                                    &socket,
                                    retry_run.as_ref(),
                                    retry_notices,
                                    ApprovalTry::Second,
                                )
                                .await;
                        }
                    }
                }
                #[cfg(feature = "test-support")]
                if has_run {
                    delivery
                        .transport
                        .fixture_mac_delivery_event(
                            crate::approval_round::FixtureMacDeliveryEvent::MacEndingRecoveryFinished,
                        )
                        .await;
                }
                let still_live = delivery
                    .transport
                    .rounds_for_machine(&machine)
                    .is_some_and(|active| Arc::ptr_eq(&active, &socket));
                if !still_live {
                    return;
                }
                let Some(next) = run_owner.take_due_or_finish() else {
                    return;
                };
                if ledger_full && !delivered_any {
                    delivery.transport.wait_for_retry().await;
                    let still_live = delivery
                        .transport
                        .rounds_for_machine(&machine)
                        .is_some_and(|active| Arc::ptr_eq(&active, &socket));
                    if !still_live {
                        return;
                    }
                }
                current = next;
            }
        })
    }

    pub(crate) fn recover_notices_after_announcement(
        self,
        machine: ValidatedMachineConnection,
    ) -> LinkCallCompletion {
        self.recover_round(machine, None, true)
    }

    async fn run_recovery_pass(
        &self,
        machine: &ValidatedMachineConnection,
        socket: &Arc<SocketApprovalRounds>,
        run: Option<&RouterRunId>,
        notices: bool,
        attempt: ApprovalTry,
    ) -> (StreamPassOutcome, StreamPassOutcome) {
        let stop_reading = Arc::new(AtomicBool::new(false));
        let ending_pass = async {
            let Some(run) = run else {
                return StreamPassOutcome::default();
            };
            self.stream_ending_pass(machine, socket, run.clone(), attempt, &stop_reading)
                .await
        };
        let notice_pass = async {
            if !notices {
                return StreamPassOutcome::default();
            }
            self.stream_notice_pass(machine, socket, attempt, &stop_reading)
                .await
        };
        join(ending_pass, notice_pass).await
    }

    async fn stream_ending_pass(
        &self,
        machine: &ValidatedMachineConnection,
        initial_socket: &Arc<SocketApprovalRounds>,
        run: RouterRunId,
        attempt: ApprovalTry,
        stop_reading: &Arc<AtomicBool>,
    ) -> StreamPassOutcome {
        let address = MacCallAddress::DeliverEnding(ApprovalHolderTarget {
            organization_id: machine.organization_id().clone(),
            machine_id: machine.machine_id().clone(),
            enrollment_id: machine.enrollment_id().clone(),
            router_run: run.clone(),
        });
        let read_failed = Arc::new(AtomicBool::new(false));
        struct EndingStreamState<Transactions> {
            delivery: ApprovalDelivery<Transactions>,
            machine: ValidatedMachineConnection,
            initial_socket: Arc<SocketApprovalRounds>,
            run: RouterRunId,
            address: MacCallAddress,
            stop_reading: Arc<AtomicBool>,
            read_failed: Arc<AtomicBool>,
            cursor: Option<ApprovalEndingCursor>,
            page: VecDeque<CommittedApprovalOffer>,
            done: bool,
        }
        let initial = EndingStreamState {
            delivery: self.clone(),
            machine: machine.clone(),
            initial_socket: Arc::clone(initial_socket),
            run,
            address,
            stop_reading: Arc::clone(stop_reading),
            read_failed: Arc::clone(&read_failed),
            cursor: None,
            page: VecDeque::new(),
            done: false,
        };
        let offers = stream::unfold(initial, |mut state| async move {
            loop {
                if state.stop_reading.load(Ordering::SeqCst) {
                    return None;
                }
                if let Some(item) = state.page.pop_front() {
                    return Some((item, state));
                }
                if state.done {
                    return None;
                }
                let still_live = state
                    .delivery
                    .transport
                    .rounds_for(&state.address, None)
                    .is_some_and(|current| Arc::ptr_eq(&state.initial_socket, &current));
                if !still_live {
                    return None;
                }
                match state
                    .delivery
                    .application
                    .apply_holder_on(
                        state.machine.clone(),
                        state.run.clone(),
                        HolderCommand::Recover {
                            after: state.cursor.take(),
                        },
                        Some(crate::approval_delivery::LiveLeaseRuns(
                            state.delivery.transport.clone(),
                        )),
                    )
                    .await
                {
                    Ok(HolderApplied::Answer {
                        reply: HolderReply::Recover(Ok(next)),
                        offers,
                        ..
                    }) => {
                        state
                            .delivery
                            .reclaim_settled(offers.settled_mac_calls)
                            .await;
                        for lease in offers.leases {
                            state
                                .delivery
                                .transport
                                .send_lease(crate::approval_delivery::lease_call(lease))
                                .await;
                        }
                        state.page.extend(offers.endings);
                        state.cursor = next;
                        if state.cursor.is_none() {
                            state.done = true;
                        }
                    }
                    Ok(HolderApplied::Answer {
                        reply: HolderReply::Recover(Err(refusal)),
                        ..
                    }) => {
                        tracing::debug!(
                            ?refusal,
                            "registered holder no longer has approval authority"
                        );
                        return None;
                    }
                    Ok(HolderApplied::Answer {
                        reply:
                            HolderReply::Register(_)
                            | HolderReply::Ack(_)
                            | HolderReply::Expire(_)
                            | HolderReply::Raise(_)
                            | HolderReply::Stop(_)
                            | HolderReply::DeliveryAnswer,
                        ..
                    }) => {
                        tracing::error!("approval recovery returned the wrong reply");
                        return None;
                    }
                    Ok(HolderApplied::AuthorityLapsed(cause)) => {
                        tracing::debug!(?cause, "registered approval link authority lapsed");
                        return None;
                    }
                    Err(failure) => {
                        tracing::warn!(?failure, "approval ending recovery failed");
                        if is_transient_ending_read_failure(&failure) {
                            state.read_failed.store(true, Ordering::SeqCst);
                        }
                        return None;
                    }
                }
            }
        });
        let delivery = self.clone();
        let initial_socket = Arc::clone(initial_socket);
        let stop_reading = Arc::clone(stop_reading);
        let mut attempts = std::pin::pin!(
            offers
                .map(move |ending| {
                    let delivery = delivery.clone();
                    let socket = Arc::clone(&initial_socket);
                    let stop = Arc::clone(&stop_reading);
                    async move {
                        let offer = Offer::Ending(ending);
                        let _guard = socket.begin_recovery_offer(&offer.key());
                        #[cfg(feature = "test-support")]
                        delivery
                            .transport
                            .fixture_mac_delivery_event(offer.before())
                            .await;
                        let outcome = delivery.offer_single_item(&socket, &offer, attempt).await;
                        if outcome == OfferOutcome::LedgerFull {
                            stop.store(true, Ordering::SeqCst);
                        }
                        #[cfg(feature = "test-support")]
                        delivery
                            .transport
                            .fixture_mac_delivery_event(offer.after())
                            .await;
                        outcome
                    }
                })
                .buffer_unordered(OPEN_OFFERS)
        );
        let mut summary = StreamPassOutcome::default();
        while let Some(outcome) = attempts.next().await {
            match outcome {
                OfferOutcome::Done => summary.delivered_any = true,
                OfferOutcome::NotNeeded => {}
                OfferOutcome::Retry => summary.needs_retry = true,
                OfferOutcome::LedgerFull => summary.ledger_full = true,
            }
        }
        if read_failed.load(Ordering::SeqCst) {
            summary.needs_retry = true;
        }
        summary
    }

    async fn stream_notice_pass(
        &self,
        machine: &ValidatedMachineConnection,
        initial_socket: &Arc<SocketApprovalRounds>,
        attempt: ApprovalTry,
        stop_reading: &Arc<AtomicBool>,
    ) -> StreamPassOutcome {
        struct NoticeStreamState<Transactions> {
            delivery: ApprovalDelivery<Transactions>,
            machine: ValidatedMachineConnection,
            initial_socket: Arc<SocketApprovalRounds>,
            stop_reading: Arc<AtomicBool>,
            excluded: Vec<central_link_protocol::MacCallDeliveryKey>,
            cursor: Option<ApprovalNoticeCursor>,
            page: VecDeque<CommittedApprovalNotice>,
            done: bool,
        }
        let initial = NoticeStreamState {
            delivery: self.clone(),
            machine: machine.clone(),
            initial_socket: Arc::clone(initial_socket),
            stop_reading: Arc::clone(stop_reading),
            excluded: self.transport.excluded_from_recovery_pass(machine),
            cursor: None,
            page: VecDeque::new(),
            done: false,
        };
        let offers = stream::unfold(initial, |mut state| async move {
            loop {
                if state.stop_reading.load(Ordering::SeqCst) {
                    return None;
                }
                if let Some(item) = state.page.pop_front() {
                    let (_, destination, request_id) = item.clone().into_destination();
                    let key = central_link_protocol::MacCallDeliveryKey::Notice(
                        request_id,
                        destination.session_id,
                    );
                    if state.excluded.contains(&key) {
                        continue;
                    }
                    return Some((item, state));
                }
                if state.done {
                    return None;
                }
                let still_live = state
                    .delivery
                    .transport
                    .rounds_for_machine(&state.machine)
                    .is_some_and(|current| Arc::ptr_eq(&state.initial_socket, &current));
                if !still_live {
                    return None;
                }
                let organization = state.machine.organization_id().clone();
                let connection = state.machine.clone();
                let clock = state.delivery.application.clock.clone();
                let ids = state.delivery.application.ids.clone();
                let cursor = state.cursor.take();
                let outcome = commit_approval(
                    state.delivery.application.transactions.clone(),
                    organization,
                    ApprovalAlarmPublication::WithCommit,
                    move |loan, scope| recover_page(loan, scope, connection, cursor, clock, ids),
                )
                .await;
                let (proof, pending) = match outcome {
                    Ok((_, None)) => return None,
                    Ok((proof, Some(pending))) => (proof, pending),
                    Err(failure) => {
                        // A notice page that cannot be read waits for the next start of the
                        // recovery, as before; the endings do not depend on it.
                        tracing::warn!(?failure, "approval notice recovery failed");
                        return None;
                    }
                };
                let (next, effects) = pending;
                match effects.release(&proof) {
                    Ok(effects) => {
                        state.delivery.application.mark_committed(&effects);
                        state
                            .delivery
                            .reclaim_settled(effects.settled_mac_calls)
                            .await;
                        state.page.extend(effects.notices);
                        state.cursor = next;
                        if state.cursor.is_none() {
                            state.done = true;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(?error, "approval notice recovery lost its commit proof");
                        return None;
                    }
                }
            }
        });
        let delivery = self.clone();
        let initial_socket = Arc::clone(initial_socket);
        let stop_reading = Arc::clone(stop_reading);
        let mut attempts = std::pin::pin!(
            offers
                .map(move |notice| {
                    let delivery = delivery.clone();
                    let socket = Arc::clone(&initial_socket);
                    let stop = Arc::clone(&stop_reading);
                    async move {
                        let offer = Offer::Notice(notice);
                        let _guard = socket.begin_recovery_offer(&offer.key());
                        #[cfg(feature = "test-support")]
                        delivery
                            .transport
                            .fixture_mac_delivery_event(offer.before())
                            .await;
                        let outcome = delivery.offer_single_item(&socket, &offer, attempt).await;
                        if outcome == OfferOutcome::LedgerFull {
                            stop.store(true, Ordering::SeqCst);
                        }
                        #[cfg(feature = "test-support")]
                        delivery
                            .transport
                            .fixture_mac_delivery_event(offer.after())
                            .await;
                        outcome
                    }
                })
                .buffer_unordered(OPEN_OFFERS)
        );
        let mut summary = StreamPassOutcome::default();
        while let Some(outcome) = attempts.next().await {
            match outcome {
                OfferOutcome::Done => summary.delivered_any = true,
                OfferOutcome::NotNeeded => {}
                OfferOutcome::Retry => summary.needs_retry = true,
                OfferOutcome::LedgerFull => summary.ledger_full = true,
            }
        }
        summary
    }
}

const fn is_transient_ending_read_failure(
    failure: &crate::approval_dispatch::ApprovalDispatchFailure,
) -> bool {
    match failure {
        crate::approval_dispatch::ApprovalDispatchFailure::Transaction(
            crate::ApprovalTransactionFailure::Store(store)
            | crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Store(store))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Store(store),
            ),
        ) => !matches!(store, StoreFailure::Corrupt { .. }),
        crate::approval_dispatch::ApprovalDispatchFailure::Transaction(
            crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::GuardChanged,
            ),
        ) => true,
        crate::approval_dispatch::ApprovalDispatchFailure::Transaction(
            crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Wiring(_))
            | crate::ApprovalTransactionFailure::RolledBack(
                fleet_approvals::ApprovalApplyFailure::Lifecycle(_),
            ),
        )
        | crate::approval_dispatch::ApprovalDispatchFailure::Release(_) => false,
    }
}

type PendingNoticePage = Option<(Option<ApprovalNoticeCursor>, PendingApprovalEffects)>;

fn recover_page<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    scope: ApprovalCommitScope,
    machine: ValidatedMachineConnection,
    cursor: Option<ApprovalNoticeCursor>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
) -> ApprovalTransactionFuture<'loan, PendingNoticePage>
where
    Transaction: ApprovalStoreTransaction<Database = Db> + 'loan,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    Box::pin(async move {
        let (sampled, lapse) =
            recheck_lent_link_authority(loan, machine.attachment_ref(), clock.as_ref()).await?;
        if lapse.is_some() {
            return Ok(None);
        }
        let time = fleet_approvals::ApprovalApplyingTime::read(loan, sampled).await?;
        let clock = ApprovalApplyingClock(time.now());
        let mut row_ids = ApprovalApplyingIds(ids.as_ref());
        let mut store = ApprovalStore::new(
            &scope,
            loan,
            &ActorApprovalSessionFacts,
            &clock,
            &mut row_ids,
        );
        match store
            .recover_machine_notices(&machine, cursor.as_ref())
            .await?
        {
            ApprovalNoticeRecovery::NoneOwed => Ok(None),
            ApprovalNoticeRecovery::Page { next } => {
                let effects = store.finish_effects();
                time.persist(loan).await?;
                Ok(Some((next, effects)))
            }
        }
    })
}

#[cfg(test)]
#[path = "approval_paged_recovery_test.rs"]
mod paged_recovery_tests;

#[cfg(test)]
#[path = "approval_round_backpressure_test.rs"]
mod round_backpressure_tests;

#[cfg(test)]
#[path = "approval_saturation_hegel_test.rs"]
mod saturation_hegel_tests;
