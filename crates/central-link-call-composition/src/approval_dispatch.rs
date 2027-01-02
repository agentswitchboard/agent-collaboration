use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFailure, ApprovalTransactionFuture,
    OrganizationApprovalTransactions, OrganizationLoanFailure,
    approval_transaction::commit_approval_with_publication,
};
use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, Raise, RaiseReply, RegisterRunReply, RouterRunId,
    RunRefusal, StopReply, StopRequest,
};
use central_link_protocol::{LinkCallRefusal, MachineLinkCloseCode, TypedCallResult};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, ValidatedMachineConnection, recheck_lent_link_authority,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalApplyingStore, ApprovalCommitScope,
    ApprovalEndingCursor, ApprovalHolderAdmission, ApprovalRefusal, ApprovalReleaseFailure,
    ApprovalReplyAddress, CommittedApprovalEffects, PendingApprovalEffects, PendingApprovalReply,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, IdSource, SyncTime, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{future::Future, pin::Pin, sync::Arc};

pub(crate) struct ApprovalLinkApplication<Transactions> {
    pub live_changes: Arc<collaboration_central_core::LiveChanges>,
    pub transactions: Arc<Transactions>,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdSource>,
}

impl<T> ApprovalLinkApplication<T> {
    pub(crate) fn mark_committed(&self, effects: &CommittedApprovalEffects) {
        if effects.person_visible_changed {
            self.live_changes
                .mark_committed(central_link_protocol::LiveTopic::Approvals);
        }
    }
}

impl<T> Clone for ApprovalLinkApplication<T> {
    fn clone(&self) -> Self {
        Self {
            live_changes: self.live_changes.clone(),
            transactions: self.transactions.clone(),
            clock: self.clock.clone(),
            ids: self.ids.clone(),
        }
    }
}

pub(crate) type ApprovalStore<'loan, Transaction> =
    ApprovalApplyingStore<'loan, Transaction, ActorApprovalSessionFacts>;

pub(crate) enum HolderCommand {
    Ack(workspace_ids::ApprovalGrantLeaseId),
    Expire(workspace_ids::ApprovalGrantLeaseId),
    Register,
    Raise(Box<Raise>),
    Stop(StopRequest),
    DeliveryAnswer {
        request: Box<DeliverEndingRequest>,
        reply: DeliverEndingReply,
    },
    Recover {
        after: Option<ApprovalEndingCursor>,
    },
}

pub(crate) enum HolderReply {
    Ack(approval_request_protocol::ActivateApprovalLeaseAckReply),
    Expire(approval_request_protocol::ExpireApprovalLeaseReply),
    Register(RegisterRunReply),
    Raise(RaiseReply),
    Stop(StopReply),
    DeliveryAnswer,
    Recover(Result<Option<ApprovalEndingCursor>, RunRefusal>),
}

enum PendingHolderReply {
    Ack(PendingApprovalReply<approval_request_protocol::ActivateApprovalLeaseAckReply>),
    Expire(PendingApprovalReply<approval_request_protocol::ExpireApprovalLeaseReply>),
    Register(PendingApprovalReply<RegisterRunReply>),
    Raise(PendingApprovalReply<RaiseReply>),
    Stop(PendingApprovalReply<StopReply>),
    DeliveryAnswer(PendingApprovalReply<()>),
    Recover(PendingApprovalReply<Result<Option<ApprovalEndingCursor>, RunRefusal>>),
}

impl PendingHolderReply {
    fn release(
        self,
        proof: &fleet_approvals::ApprovalCommitProof,
        address: &ApprovalReplyAddress,
    ) -> Result<HolderReply, ApprovalReleaseFailure> {
        match self {
            Self::Ack(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Ack),
            Self::Expire(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Expire),
            Self::Register(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Register),
            Self::Raise(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Raise),
            Self::Stop(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Stop),
            Self::DeliveryAnswer(reply) => reply
                .take_for_recipient(proof, address)
                .map(|()| HolderReply::DeliveryAnswer),
            Self::Recover(reply) => reply
                .take_for_recipient(proof, address)
                .map(HolderReply::Recover),
        }
    }
}

enum PendingHolderApply {
    Applied {
        reply: Box<PendingHolderReply>,
        address: ApprovalReplyAddress,
        effects: PendingApprovalEffects,
    },
    AuthorityLapsed(MachineLinkCloseCode),
}

pub(crate) enum HolderApplied {
    Answer {
        reply: HolderReply,
        offers: CommittedApprovalEffects,
        publication_failure: Option<central_storage::AlarmPublicationFailure>,
    },
    AuthorityLapsed(MachineLinkCloseCode),
}

#[derive(Debug)]
pub(crate) enum ApprovalDispatchFailure {
    Transaction(ApprovalTransactionFailure),
    Release(ApprovalReleaseFailure),
}

impl<Transactions, Db> ApprovalLinkApplication<Transactions>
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
    pub fn apply_holder<'call>(
        &'call self,
        machine: ValidatedMachineConnection,
        run: RouterRunId,
        command: HolderCommand,
    ) -> Pin<Box<dyn Future<Output = Result<HolderApplied, ApprovalDispatchFailure>> + Send + 'call>>
    {
        self.apply_holder_on(machine, run, command, None)
    }

    pub(crate) fn apply_holder_on(
        &self,
        machine: ValidatedMachineConnection,
        run: RouterRunId,
        command: HolderCommand,
        capabilities: Option<crate::approval_delivery::LiveLeaseRuns>,
    ) -> Pin<Box<dyn Future<Output = Result<HolderApplied, ApprovalDispatchFailure>> + Send + '_>>
    {
        Box::pin(async move {
            let organization = machine.organization_id().clone();
            let clock = self.clock.clone();
            let ids = self.ids.clone();
            let (proof, committed) = commit_approval_with_publication(
                self.transactions.clone(),
                organization,
                ApprovalAlarmPublication::WithCommit,
                move |loan, scope| {
                    apply_checked_holder(
                        loan,
                        scope,
                        (machine, run),
                        clock,
                        ids,
                        command,
                        capabilities,
                    )
                },
            )
            .await
            .map_err(ApprovalDispatchFailure::Transaction)?;
            match committed.output {
                PendingHolderApply::AuthorityLapsed(cause) => {
                    Ok(HolderApplied::AuthorityLapsed(cause))
                }
                PendingHolderApply::Applied {
                    reply,
                    address,
                    effects,
                } => Ok(HolderApplied::Answer {
                    reply: reply
                        .release(&proof, &address)
                        .map_err(ApprovalDispatchFailure::Release)?,
                    offers: effects
                        .release(&proof)
                        .inspect(|effects| self.mark_committed(effects))
                        .map_err(ApprovalDispatchFailure::Release)?,
                    publication_failure: committed.publication_failure,
                }),
            }
        })
    }
}

fn apply_checked_holder<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    scope: ApprovalCommitScope,
    (machine, run): (ValidatedMachineConnection, RouterRunId),
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    command: HolderCommand,
    capabilities: Option<crate::approval_delivery::LiveLeaseRuns>,
) -> ApprovalTransactionFuture<'loan, PendingHolderApply>
where
    Transaction: fleet_approvals::ApprovalStoreTransaction<Database = Db> + 'loan,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    Box::pin(async move {
        let (applying_at, lapse) =
            recheck_lent_link_authority(loan, machine.attachment_ref(), clock.as_ref()).await?;
        if let Some(cause) = lapse {
            return Ok(PendingHolderApply::AuthorityLapsed(cause));
        }
        let holder = ApprovalHolderAdmission::for_connection(&machine, run);
        let address = ApprovalReplyAddress::Holder(holder.holder_scope().clone());
        let applying_clock = ApprovalApplyingClock(
            crate::approval_applying_time::observe_applying_time(loan, applying_at).await?,
        );
        let mut row_ids = ApprovalApplyingIds(ids.as_ref());
        let mut store = ApprovalApplyingStore::new(
            &scope,
            loan,
            &ActorApprovalSessionFacts,
            &applying_clock,
            &mut row_ids,
        );
        if let Some(caps) = &capabilities {
            store = store.with_lease_capabilities(caps);
        }
        let reply = match command {
            HolderCommand::Ack(id) => {
                PendingHolderReply::Ack(store.acknowledge_lease(&holder, id).await?)
            }
            HolderCommand::Expire(id) => {
                PendingHolderReply::Expire(store.expire_lease(&holder, id).await?)
            }
            HolderCommand::Register => {
                PendingHolderReply::Register(store.register_approval_run(&holder).await?)
            }
            HolderCommand::Raise(raise) => {
                PendingHolderReply::Raise(store.raise_from_holder(&holder, raise).await?)
            }
            HolderCommand::Stop(stop) => {
                PendingHolderReply::Stop(store.stop_from_holder(&holder, stop).await?)
            }
            HolderCommand::DeliveryAnswer { request, reply } => PendingHolderReply::DeliveryAnswer(
                store
                    .record_holder_delivery(&holder, request, reply)
                    .await?,
            ),
            HolderCommand::Recover { after } => {
                if after.is_none() {
                    store.offer_run_leases(&holder).await?;
                }
                PendingHolderReply::Recover(
                    store
                        .recover_owed_approval_endings(&holder, after.as_ref())
                        .await?,
                )
            }
        };
        let effects = store.finish_effects();
        Ok(PendingHolderApply::Applied {
            reply: Box::new(reply),
            address,
            effects,
        })
    })
}

pub(crate) struct ApprovalApplyingClock(pub SyncTime);

impl Clock for ApprovalApplyingClock {
    fn now(&self) -> SyncTime {
        self.0
    }
}

pub(crate) struct ApprovalApplyingIds<'clock>(pub &'clock dyn IdSource);

impl central_engine_model::IdSource for ApprovalApplyingIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

#[cfg(test)]
#[path = "approval_dispatch_test.rs"]
mod tests;

pub(crate) fn refused(reason: LinkCallRefusal) -> CentralCallWork {
    TypedCallResult::Refused { reason }.into()
}

pub(crate) fn report_approval_failure(
    failure: ApprovalDispatchFailure,
) -> Result<CentralCallWork, StoreFailure> {
    match failure {
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::Store(failure)) => {
            Err(failure)
        }
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::Loan(
            OrganizationLoanFailure::Store(failure),
        )) => Err(failure),
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::Loan(
            OrganizationLoanFailure::Wiring(fault),
        )) => {
            tracing::error!(?fault, "approval transaction owner did not match admission");
            Err(corrupt("signin_organization_identity.id"))
        }
        ApprovalDispatchFailure::Release(
            fault @ (ApprovalReleaseFailure::OtherCommit | ApprovalReleaseFailure::OtherRecipient),
        ) => {
            tracing::error!(?fault, "committed approval custody mismatch");
            Err(StoreFailure::AnswerLost)
        }
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::RolledBack(failure)) => {
            match failure {
                ApprovalApplyFailure::Store(
                    failure @ (StoreFailure::Unavailable
                    | StoreFailure::AnswerLost
                    | StoreFailure::AlarmUnpublishable { .. }),
                ) => Err(failure),
                terminal @ (ApprovalApplyFailure::GuardChanged
                | ApprovalApplyFailure::Store(StoreFailure::Corrupt { .. })
                | ApprovalApplyFailure::Lifecycle(
                    ApprovalRefusal::InvalidRetainedEnding
                    | ApprovalRefusal::InvalidDigest
                    | ApprovalRefusal::DeadlineOutOfRange
                    | ApprovalRefusal::ApplyingTimeOutOfRange
                    | ApprovalRefusal::InvalidInitialRoute,
                )) => {
                    tracing::error!(?terminal, "approval apply rolled back");
                    Ok(refused(LinkCallRefusal::CentralFault))
                }
            }
        }
    }
}
