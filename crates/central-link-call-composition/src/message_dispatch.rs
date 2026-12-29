#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Authenticates sender reads and recipient wait reports on the organization's machine link.

use central_engine_model::EngineTime;
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    message_wait_rpc::{
        MessageStatusDetailReply, MessageStatusDetailRpc, ReportMessageWaitsRpc, WaitsReported,
    },
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, ValidatedMachineConnection, message_status_detail,
    recheck_lent_link_authority, report_message_waits,
};
use fleet_actor_identity::SessionService;
use fleet_approvals::ApprovalStoreTransaction;
use fleet_identity_protocol::PresentedSessionSecret;
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::{Envelope, Rpc};
use fleet_runtime_ports::{Clock, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;

use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFuture, OrganizationApprovalTransactions,
    approval_dispatch::{
        ApprovalDispatchFailure, ApprovalLinkApplication, report_approval_failure,
    },
};

pub(crate) enum MessageLinkCall {
    Detail(<MessageStatusDetailRpc as Rpc>::Request),
    Report(<ReportMessageWaitsRpc as Rpc>::Request),
}

#[derive(Debug)]
pub(crate) enum MessageApplied {
    Refused(LinkCallRefusal),
    Answered(Box<CentralCallReply>),
}

pub(crate) async fn dispatch_message_call<Transactions, Db>(
    application: &ApprovalLinkApplication<Transactions>,
    machine: &ValidatedMachineConnection,
    call: Result<MessageLinkCall, LinkCallRefusal>,
) -> Result<CentralCallWork, StoreFailure>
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
    let call = match call {
        Ok(call) => call,
        Err(reason) => return Ok(TypedCallResult::Refused { reason }.into()),
    };
    let applying = machine.clone();
    let clock = application.clock.clone();
    let committed = application
        .transactions
        .apply_approval(
            machine.organization_id().clone(),
            ApprovalAlarmPublication::AtDueBatchEnd,
            move |loan| apply_message_call(loan, applying, call, clock),
        )
        .await;
    match committed {
        Ok(committed) => match committed.output {
            MessageApplied::Refused(reason) => Ok(TypedCallResult::Refused { reason }.into()),
            MessageApplied::Answered(reply) => Ok(CentralCallWork {
                machine_change_notices: Vec::new(),
                result: match committed.publication_failure {
                    None => Ok(TypedCallResult::Answered { reply: *reply }),
                    Some(reason) => Err(StoreFailure::AlarmUnpublishable { reason }),
                },
                committed_delivery: None,
                mail_backlog_ready: None,
                completion: None,
            }),
        },
        Err(failure) => report_approval_failure(ApprovalDispatchFailure::Transaction(failure)),
    }
}

pub(crate) fn apply_message_call<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    machine: ValidatedMachineConnection,
    call: MessageLinkCall,
    clock: Arc<dyn Clock>,
) -> ApprovalTransactionFuture<'loan, MessageApplied>
where
    Transaction: ApprovalStoreTransaction<Database = Db> + 'loan,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    Box::pin(async move {
        let (sampled, lapse) =
            recheck_lent_link_authority(loan, machine.attachment_ref(), clock.as_ref()).await?;
        if let Some(cause) = lapse {
            return Ok(MessageApplied::Refused(LinkCallRefusal::AuthorityLapsed {
                cause,
            }));
        }
        // The one time this call acts at: read inside the transaction, after the host's lock.
        let now = EngineTime::from_timestamp_millis(sampled.unix_millis())
            .ok_or_else(|| corrupt("actor_machine_sessions.authenticated_at"))?;
        let organization = machine.organization_id().clone();
        let reply = match call {
            MessageLinkCall::Detail(call) => {
                let proof = PresentedSessionSecret::Secret {
                    secret: call.secret,
                };
                let Ok(admission) = SessionService::in_transaction(loan)
                    .plan_typed_link_session(&machine, &call.session_id, &proof, now)
                    .await?
                else {
                    return Ok(MessageApplied::Refused(
                        LinkCallRefusal::SessionProofNotAccepted,
                    ));
                };
                let detail = message_status_detail(
                    loan,
                    &call.input,
                    &admission.session.scoped_session().session_id,
                    now,
                )
                .await?;
                if let Some(guard) = admission.confirmation {
                    fleet_engine::apply_guarded_statements(loan, vec![guard]).await?;
                }
                MessageStatusDetailRpc::reply(Envelope {
                    target: organization,
                    body: MessageStatusDetailReply { detail },
                })
            }
            MessageLinkCall::Report(batch) => {
                report_message_waits(loan, machine.machine_id(), batch.reports(), now).await?;
                ReportMessageWaitsRpc::reply(Envelope {
                    target: organization,
                    body: WaitsReported {},
                })
            }
        };
        Ok(MessageApplied::Answered(Box::new(reply)))
    })
}

#[cfg(test)]
#[path = "message_dispatch_test.rs"]
mod tests;
