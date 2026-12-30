//! Lend the organization transaction to the owner services, publishing the
//! new due marks only when a write was admitted.
use super::{
    CentralTransaction, ColumnIndex, Database, Decode, Encode, IntoArguments,
    OrganizationApprovalTransactions, SessionService, StoreFailure, Type, TypedCallResult,
};
use crate::{
    ApprovalAlarmPublication, EngineAlarmMarking, approval_authority_end::settlement_store_failure,
    approval_dispatch::ApprovalLinkApplication,
};
use collaboration_central_core::{
    AdmittedPersonAutomation, AdmittedScheduleRecipient, CentralCallDispatch,
};
use fleet_identity_protocol::SessionRecipientStanding;

pub(super) async fn dispatch<Transactions, Db>(
    application: &ApprovalLinkApplication<Transactions>,
    call: AdmittedPersonAutomation,
) -> CentralCallDispatch
where
    Transactions: OrganizationApprovalTransactions,
    for<'connection> Transactions::Transaction<'connection>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    let clock = application.clock.clone();
    let ids = application.ids.clone();
    let is_write = call.is_write();
    let committed = application
        .transactions
        .apply_approval(
            call.organization().clone(),
            ApprovalAlarmPublication::WithCommit,
            move |loan| {
                Box::pin(async move {
                    let result = call
                        .apply(
                            loan,
                            clock.as_ref(),
                            ids.as_ref(),
                            |tx, target| {
                                Box::pin(async move {
                                    Ok(
                                        match SessionService::in_transaction(tx)
                                            .recipient_standing(target)
                                            .await?
                                        {
                                            SessionRecipientStanding::Live { session_id } => {
                                                AdmittedScheduleRecipient::Admitted {
                                                    central_session_id: Some(session_id),
                                                }
                                            }
                                            SessionRecipientStanding::Closed { .. } => {
                                                AdmittedScheduleRecipient::Closed
                                            }
                                            SessionRecipientStanding::Missing
                                            | SessionRecipientStanding::Ended
                                            | SessionRecipientStanding::Detached { .. }
                                            | SessionRecipientStanding::WorkspaceNotAllowed => {
                                                AdmittedScheduleRecipient::Refused
                                            }
                                        },
                                    )
                                })
                            },
                            |tx, target| {
                                Box::pin(async move {
                                    SessionService::in_transaction(tx)
                                        .recipient_standing(target)
                                        .await
                                })
                            },
                        )
                        .await?;
                    if is_write && matches!(&result, TypedCallResult::Answered { .. }) {
                        loan.mark_engine_alarm_dirty();
                    }
                    Ok(result)
                })
            },
        )
        .await
        .map_err(settlement_store_failure)?;
    if let Some(reason) = committed.publication_failure {
        return Err(StoreFailure::AlarmUnpublishable { reason });
    }
    Ok(committed.output)
}
