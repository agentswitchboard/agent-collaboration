//! Re-offer unread approvals after the destination machine reconnects.
use std::sync::Arc;

use central_link_protocol::{
    MacCallAddress,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeEnvelope},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    LinkCallCompletion, ValidatedMachineConnection, recheck_lent_link_authority,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalCommitScope, ApprovalEnrollment, ApprovalNoticeCursor,
    ApprovalNoticeRecovery, ApprovalSession, ApprovalStoreTransaction, PendingApprovalEffects,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, IdSource};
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
    approval_transaction::commit_approval,
};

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
                if let Some(run) = current.run {
                    #[cfg(feature = "test-support")]
                    delivery
                        .transport
                        .fixture_mac_delivery_event(
                            crate::approval_round::FixtureMacDeliveryEvent::MacEndingRecoveryStarted,
                        )
                        .await;
                    delivery
                        .recover_ending_pages(&machine, &socket, run, current.notices)
                        .await;
                } else if current.notices {
                    let mut recovered = fleet_approvals::CommittedApprovalEffects::default();
                    delivery
                        .collect_notice_pages(&machine, &mut recovered)
                        .await;
                    if !recovered.is_empty() {
                        let _ = delivery
                            .offer_rounds(recovered, crate::ApprovalTry::Recovery)
                            .await;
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

    pub(crate) async fn recover_ending_pages(
        &self,
        machine: &ValidatedMachineConnection,
        initial_socket: &Arc<crate::SocketApprovalRounds>,
        run: approval_request_protocol::RouterRunId,
        notices: bool,
    ) {
        let mut pending_notices = fleet_approvals::CommittedApprovalEffects::default();
        if notices {
            self.collect_notice_pages(machine, &mut pending_notices)
                .await;
        }
        let address = MacCallAddress::DeliverEnding(ApprovalHolderTarget {
            organization_id: machine.organization_id().clone(),
            machine_id: machine.machine_id().clone(),
            enrollment_id: machine.enrollment_id().clone(),
            router_run: run.clone(),
        });
        let mut cursor = None;
        loop {
            match self
                .application
                .apply_holder(
                    machine.clone(),
                    run.clone(),
                    HolderCommand::Recover { after: cursor },
                )
                .await
            {
                Ok(HolderApplied::Answer {
                    reply: HolderReply::Recover(Ok(next)),
                    mut offers,
                    ..
                }) => {
                    if !pending_notices.is_empty() {
                        let mut first_notices = std::mem::take(&mut pending_notices);
                        offers
                            .settled_mac_calls
                            .append(&mut first_notices.settled_mac_calls);
                        offers.notices.append(&mut first_notices.notices);
                    }
                    let progress = if !offers.is_empty() {
                        self.offer_rounds(offers, crate::ApprovalTry::Recovery)
                            .await
                    } else {
                        crate::approval_round_offers::BatchProgress::Completed
                    };
                    if progress == crate::approval_round_offers::BatchProgress::LedgerFull {
                        // Do not advance past a page that met a full ledger; the next freed
                        // place starts a fresh pass from the beginning.
                        return;
                    }
                    cursor = next;
                    if cursor.is_none() {
                        return;
                    }
                    let still_live = self
                        .transport
                        .rounds_for(&address, None)
                        .is_some_and(|current| Arc::ptr_eq(initial_socket, &current));
                    if !still_live {
                        return;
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
                    break;
                }
                Ok(HolderApplied::Answer {
                    reply:
                        HolderReply::Register(_)
                        | HolderReply::Raise(_)
                        | HolderReply::Stop(_)
                        | HolderReply::DeliveryAnswer,
                    ..
                }) => {
                    tracing::error!("approval recovery returned the wrong reply");
                    break;
                }
                Ok(HolderApplied::AuthorityLapsed(cause)) => {
                    tracing::debug!(?cause, "registered approval link authority lapsed");
                    break;
                }
                Err(failure) => {
                    tracing::warn!(?failure, "approval ending recovery failed");
                    break;
                }
            }
        }
        if !pending_notices.is_empty() {
            let _ = self
                .offer_rounds(pending_notices, crate::ApprovalTry::Recovery)
                .await;
        }
    }

    pub(crate) async fn collect_notice_pages(
        &self,
        machine: &ValidatedMachineConnection,
        offers: &mut fleet_approvals::CommittedApprovalEffects,
    ) {
        let mut cursor = None;
        loop {
            let organization = machine.organization_id().clone();
            let connection = machine.clone();
            let clock = self.application.clock.clone();
            let ids = self.application.ids.clone();
            let outcome = commit_approval(
                self.application.transactions.clone(),
                organization,
                ApprovalAlarmPublication::WithCommit,
                move |loan, scope| recover_page(loan, scope, connection, cursor, clock, ids),
            )
            .await;
            let (proof, pending) = match outcome {
                Ok((_, None)) => return,
                Ok((proof, Some(pending))) => (proof, pending),
                Err(failure) => {
                    tracing::warn!(?failure, "approval notice recovery failed");
                    return;
                }
            };
            let (next, effects) = pending;
            match effects.release(&proof) {
                Ok(mut effects) => {
                    offers
                        .settled_mac_calls
                        .append(&mut effects.settled_mac_calls);
                    offers.endings.append(&mut effects.endings);
                    offers.notices.append(&mut effects.notices);
                }
                Err(error) => {
                    tracing::warn!(?error, "approval notice recovery lost its commit proof");
                    return;
                }
            }
            cursor = next;
            if cursor.is_none() {
                return;
            }
        }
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
