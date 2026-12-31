#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Authenticates schedule commands and run reports on the organization's machine link.

use central_engine_model::EngineTime;
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    schedule_rpc::{ReportScheduleRunOutcomeRpc, ScheduleCommandRpc, ScheduleRunReportResult},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, ValidatedMachineConnection, apply_schedule_run_report,
    apply_session_schedule_command, recheck_lent_link_authority,
};
use fleet_actor_identity::SessionService;
use fleet_approvals::ApprovalStoreTransaction;
use fleet_identity_protocol::{PresentedSessionSecret, SessionRecipientStanding};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::{CorrelatedRpc, Envelope, Rpc};
use fleet_runtime_ports::{Clock, IdSource, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;

use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFuture, EngineAlarmMarking,
    OrganizationApprovalTransactions,
    approval_dispatch::{
        ApprovalDispatchFailure, ApprovalLinkApplication, report_approval_failure,
    },
};

pub(crate) enum ScheduleLinkCall {
    Command(<ScheduleCommandRpc as Rpc>::Request),
    Report(<ReportScheduleRunOutcomeRpc as Rpc>::Request),
}

impl ScheduleLinkCall {
    fn alarm_publication(&self) -> ApprovalAlarmPublication {
        match self {
            // Confirming session authentication writes a row, but cannot move a due mark.
            Self::Command(command) if command.input.operation_id().is_none() => {
                ApprovalAlarmPublication::AtDueBatchEnd
            }
            Self::Command(_) | Self::Report(_) => ApprovalAlarmPublication::WithCommit,
        }
    }
}

#[derive(Debug)]
pub(crate) enum ScheduleApplied {
    Refused(LinkCallRefusal),
    Answered(Box<CentralCallReply>),
}

pub(crate) async fn dispatch_schedule_call<Transactions, Db>(
    application: &ApprovalLinkApplication<Transactions>,
    machine: &ValidatedMachineConnection,
    call: Result<ScheduleLinkCall, LinkCallRefusal>,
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
    let ids = application.ids.clone();
    let committed = application
        .transactions
        .apply_approval(
            machine.organization_id().clone(),
            call.alarm_publication(),
            move |loan| apply_schedule_call(loan, applying, call, clock, ids),
        )
        .await;
    match committed {
        Ok(committed) => match committed.output {
            ScheduleApplied::Refused(reason) => Ok(TypedCallResult::Refused { reason }.into()),
            ScheduleApplied::Answered(reply) => Ok(CentralCallWork {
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

pub(crate) fn apply_schedule_call<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    machine: ValidatedMachineConnection,
    call: ScheduleLinkCall,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
) -> ApprovalTransactionFuture<'loan, ScheduleApplied>
where
    Transaction: ApprovalStoreTransaction<Database = Db> + EngineAlarmMarking + 'loan,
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
            return Ok(ScheduleApplied::Refused(LinkCallRefusal::AuthorityLapsed {
                cause,
            }));
        }
        // The one time this call acts at: read inside the transaction, after the host's lock.
        let now = EngineTime::from_timestamp_millis(sampled.unix_millis())
            .ok_or_else(|| corrupt("actor_machine_sessions.authenticated_at"))?;
        let organization = machine.organization_id().clone();
        let reply = match call {
            ScheduleLinkCall::Command(call) => {
                let proof = PresentedSessionSecret::Secret {
                    secret: call.secret.clone(),
                };
                let Ok(admission) = SessionService::in_transaction(loan)
                    .plan_typed_link_session(&machine, &call.session_id, &proof, now)
                    .await?
                else {
                    return Ok(ScheduleApplied::Refused(
                        LinkCallRefusal::SessionProofNotAccepted,
                    ));
                };
                let is_write = call.input.operation_id().is_some();
                let expected = ScheduleCommandRpc::reply_context(&call);
                let Some(reply) = apply_session_schedule_command(
                    loan,
                    admission.session.address().clone(),
                    call.input,
                    now,
                    ids.as_ref(),
                    |transaction, target| {
                        Box::pin(async move {
                            Ok(
                                match SessionService::in_transaction(transaction)
                                    .recipient_standing(target)
                                    .await?
                                {
                                    SessionRecipientStanding::Live { session_id } => {
                                        collaboration_central_core::AdmittedScheduleRecipient::Admitted {
                                            central_session_id: Some(session_id),
                                        }
                                    }
                                    SessionRecipientStanding::Closed {..} => collaboration_central_core::AdmittedScheduleRecipient::Closed,
                                    SessionRecipientStanding::Missing
                                    | SessionRecipientStanding::Ended
                                    | SessionRecipientStanding::Detached { .. }
                                    | SessionRecipientStanding::WorkspaceNotAllowed => {
                                        collaboration_central_core::AdmittedScheduleRecipient::Refused
                                    }
                                },
                            )
                        })
                    },
                )
                .await?
                else {
                    return Ok(ScheduleApplied::Refused(LinkCallRefusal::NotPermitted));
                };
                if let Some(confirmation) = admission.confirmation {
                    fleet_engine::apply_guarded_statements(loan, vec![confirmation]).await?;
                }
                if is_write {
                    loan.mark_engine_alarm_dirty();
                }
                let checked = ScheduleCommandRpc::check_reply(expected, reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                ScheduleCommandRpc::reply(Envelope {
                    target: organization,
                    body: ScheduleCommandRpc::into_wire(checked),
                })
            }
            ScheduleLinkCall::Report(report) => {
                let expected = ReportScheduleRunOutcomeRpc::reply_context(&report);
                let Some(reply) = apply_schedule_run_report(
                    loan,
                    machine.machine_id(),
                    machine.enrollment_id(),
                    report,
                    now,
                    ids.as_ref(),
                )
                .await?
                else {
                    return Ok(ScheduleApplied::Refused(LinkCallRefusal::NotPermitted));
                };
                if matches!(reply.result, ScheduleRunReportResult::Recorded {}) {
                    loan.mark_engine_alarm_dirty();
                }
                let checked = ReportScheduleRunOutcomeRpc::check_reply(expected, reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                ReportScheduleRunOutcomeRpc::reply(Envelope {
                    target: organization,
                    body: ReportScheduleRunOutcomeRpc::into_wire(checked),
                })
            }
        };
        Ok(ScheduleApplied::Answered(Box::new(reply)))
    })
}

#[cfg(test)]
#[path = "schedule_dispatch_test.rs"]
mod tests;
