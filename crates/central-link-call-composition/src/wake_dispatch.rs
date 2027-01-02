#![deny(clippy::wildcard_enum_match_arm)]
//! Admit a session's S4a wake call by its secret in the organization loan, then run it as that
//! session. The wire names no caller: the session the secret proves is the caller.
//!
//! An admitted write, a repeat included, marks the loan so its commit publishes the Engine
//! alarm recomputed over every due row, since the wake service changes its due rows through the
//! loan's executor. A refusal, a read or a first-fire wait never marks it, so it never
//! publishes and no alarm failure can stand in for its answer. A read still commits, since its
//! first admission may confirm the session's secret (F9).
use std::sync::Arc;

use central_engine_model::{Context, EngineTime};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, TargetCheckedCentralCall, ValidatedMachineConnection,
    apply_session_wake_command, observe_session_first_fire, recheck_lent_link_authority,
};
use fleet_actor_identity::{AuthenticatedSession, SessionService};
use fleet_approvals::ApprovalStoreTransaction;
use fleet_identity_protocol::{OrganizationId, PresentedSessionSecret, SessionSecret};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::{CorrelatedRpc, Envelope, Rpc};
use fleet_runtime_ports::{Clock, IdSource, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::CentralSessionId;

use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFuture, EngineAlarmMarking,
    OrganizationApprovalTransactions,
    approval_dispatch::{
        ApprovalApplyingIds, ApprovalDispatchFailure, ApprovalLinkApplication,
        report_approval_failure,
    },
};

/// One wake call addressed to the connection's organization, its target already checked.
pub(crate) enum WakeLinkCall {
    Command(<WakeCommandRpc as Rpc>::Request),
    Wait(<WaitWakeFirstFireRpc as Rpc>::Request),
}

impl WakeLinkCall {
    fn session(&self) -> (&CentralSessionId, &SessionSecret) {
        match self {
            Self::Command(call) => (&call.session_id, &call.secret),
            Self::Wait(call) => (&call.session_id, &call.secret),
        }
    }

    /// Whether the call may change due rows once admitted.
    fn is_write(&self) -> bool {
        match self {
            Self::Command(call) => call.input.is_write(),
            Self::Wait(_) => false,
        }
    }
}

/// The call, when it is addressed to the organization the connection belongs to.
pub(crate) fn check_wake_target<R>(
    machine: &ValidatedMachineConnection,
    request: Envelope<OrganizationId, R::Request>,
) -> Result<R::Request, LinkCallRefusal>
where
    R: CentralLinkRpc<Target = OrganizationId>,
{
    TargetCheckedCentralCall::<R>::check(machine.organization_id(), request)
        .map(TargetCheckedCentralCall::into_body)
}

/// What the loan applied: a refusal, or the checked reply for the committed call.
#[derive(Debug)]
pub(crate) enum WakeApplied {
    Refused(LinkCallRefusal),
    Answered(
        Box<CentralCallReply>,
        Vec<collaboration_central_core::CommittedMachineChangeNotice>,
    ),
}

pub(crate) async fn dispatch_wake_call<Transactions, Db>(
    application: &ApprovalLinkApplication<Transactions>,
    machine: &ValidatedMachineConnection,
    call: Result<WakeLinkCall, LinkCallRefusal>,
) -> Result<CentralCallWork, StoreFailure>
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
    let call = match call {
        Ok(call) => call,
        Err(reason) => return Ok(TypedCallResult::Refused { reason }.into()),
    };
    let applying = machine.clone();
    let clock = application.clock.clone();
    let ids = application.ids.clone();
    // Publishes only when an admitted write marked the loan (see `apply_wake_call`).
    let committed = application
        .transactions
        .apply_approval(
            machine.organization_id().clone(),
            ApprovalAlarmPublication::WithCommit,
            move |loan| apply_wake_call(loan, applying, call, clock, ids),
        )
        .await;
    match committed {
        Ok(committed) => match committed.output {
            WakeApplied::Refused(reason) => Ok(TypedCallResult::Refused { reason }.into()),
            WakeApplied::Answered(reply, machine_change_notices) => Ok(CentralCallWork {
                machine_change_notices,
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

pub(crate) fn apply_wake_call<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    machine: ValidatedMachineConnection,
    call: WakeLinkCall,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
) -> ApprovalTransactionFuture<'loan, WakeApplied>
where
    Transaction: ApprovalStoreTransaction<Database = Db> + EngineAlarmMarking + 'loan,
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
        if let Some(cause) = lapse {
            return Ok(WakeApplied::Refused(LinkCallRefusal::AuthorityLapsed {
                cause,
            }));
        }
        // The one time this call acts at: read inside the transaction, after the host's lock.
        let now = EngineTime::from_timestamp_millis(sampled.unix_millis())
            .ok_or_else(|| corrupt("actor_machine_sessions.authenticated_at"))?;
        let Some(admitted) = authenticate(loan, &machine, &call, now, ids.as_ref()).await? else {
            return Ok(WakeApplied::Refused(
                LinkCallRefusal::SessionProofNotAccepted,
            ));
        };
        let session = admitted.address().clone();
        let organization = admitted.organization_id().clone();
        // Admitted: only now may a write's commit publish the alarm. A failed apply rolls the
        // whole transaction back, publication included.
        let is_write = call.is_write();
        let mut notices = Vec::new();
        let reply = match call {
            WakeLinkCall::Command(call) => {
                let expected = WakeCommandRpc::reply_context(&call);
                let (reply, refused_recipient, changes) = apply_session_wake_command(
                    loan,
                    session,
                    call.input,
                    now,
                    ids.as_ref(),
                    |transaction, target| {
                        Box::pin(async move {
                            SessionService::in_transaction(transaction)
                                .recipient_standing(target)
                                .await
                        })
                    },
                )
                .await?;
                notices = collaboration_central_core::CommittedMachineChangeNotice::for_wakes(
                    &organization,
                    changes,
                );
                if is_write && !refused_recipient {
                    loan.mark_engine_alarm_dirty();
                }
                let checked = WakeCommandRpc::check_reply(expected, reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                WakeCommandRpc::reply(Envelope {
                    target: organization,
                    body: WakeCommandRpc::into_wire(checked),
                })
            }
            WakeLinkCall::Wait(call) => {
                let expected = WaitWakeFirstFireRpc::reply_context(&call);
                let wait = call.input;
                let reply = observe_session_first_fire(
                    loan,
                    session,
                    wait.wait_id,
                    wait.wake_id,
                    wait.after_cursor,
                    now,
                )
                .await?;
                let checked = WaitWakeFirstFireRpc::check_reply(expected, reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                WaitWakeFirstFireRpc::reply(Envelope {
                    target: organization,
                    body: WaitWakeFirstFireRpc::into_wire(checked),
                })
            }
        };
        Ok(WakeApplied::Answered(Box::new(reply), notices))
    })
}

/// The live session the call's secret proves, on this connection's enrollment. Its first
/// admission confirms the secret in this transaction (F9).
async fn authenticate<Transaction, Db>(
    loan: &mut Transaction,
    machine: &ValidatedMachineConnection,
    call: &WakeLinkCall,
    now: EngineTime,
    ids: &dyn IdSource,
) -> Result<Option<AuthenticatedSession>, StoreFailure>
where
    Transaction: ApprovalStoreTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    let (session_id, secret) = call.session();
    let proof = PresentedSessionSecret::Secret {
        secret: secret.clone(),
    };
    let mut session_ids = ApprovalApplyingIds(ids);
    let mut context = Context {
        now,
        ids: &mut session_ids,
    };
    SessionService::in_transaction(loan)
        .authenticate_live_session(machine, session_id, &proof, &mut context)
        .await
}

#[cfg(test)]
#[path = "wake_dispatch_test.rs"]
mod tests;

#[cfg(test)]
#[path = "wake_dispatch_page_test.rs"]
mod page_tests;
