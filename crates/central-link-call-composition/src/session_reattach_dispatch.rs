//! Organization-scoped dispatch for D111 Option A session reattachment:
//! Owner authorization on the person link and atomic reattach on the target machine link.
use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFuture, OrganizationApprovalTransactions,
    approval_authority_end::settlement_store_failure,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{
        ApprovalApplyingClock, ApprovalApplyingIds, ApprovalDispatchFailure, ApprovalStore,
        report_approval_failure,
    },
    approval_transaction::commit_approval_with_publication,
    session_applying_adapters::{ApplyingIds, ApplyingSecrets, FillSessionSecret},
};
use central_engine_model::{Context, EngineTime};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, MachineLinkCloseCode, TypedCallResult,
    session_lifecycle_rpc::ReattachSessionRpc,
};
use central_storage::{GuardedStatement, StoreFailure};
use collaboration_central_core::{
    CentralCallWork, MovedSessionBacklog, OwnerReattachAuthority, TargetCheckedCentralCall,
    ValidatedMachineConnection, recheck_lent_link_authority,
};
use fleet_actor_identity::{
    OwnerReattachAuthority as ActorOwnerReattachAuthority, SessionCallOutcome, SessionService,
    SessionServiceError,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalCommitScope, ApprovalNoticeRecovery,
    ApprovalStoreTransaction, PendingApprovalEffects,
};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal,
    AuthorizeSessionReattachmentReply, OrganizationId, ReattachSession, ReattachSessionReply,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::{CorrelatedRpc, Envelope};
use fleet_runtime_ports::{Clock, IdSource, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;

enum PendingReattach {
    Refused(LinkCallRefusal),
    AuthorityLapsed(MachineLinkCloseCode),
    Answer {
        reply: Box<CentralCallReply>,
        effects: PendingApprovalEffects,
        mail_backlog_ready: Option<MovedSessionBacklog>,
    },
}

pub(crate) async fn authorize_session_reattachment<Transactions, Db>(
    approvals: &crate::approval_dispatch::ApprovalLinkApplication<Transactions>,
    owner: OwnerReattachAuthority,
    request: AuthorizeSessionReattachment,
    floor_guards: Vec<GuardedStatement>,
) -> Result<AuthorizeSessionReattachmentReply, StoreFailure>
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
    let organization = owner.organization_id.clone();
    let clock = approvals.clock.clone();
    let ids = approvals.ids.clone();
    let actor_owner = ActorOwnerReattachAuthority {
        organization_id: owner.organization_id,
        person_id: owner.person_id,
        organization_revision: owner.organization_revision,
        person_revision: owner.person_revision,
        valid_until_ms: owner.valid_until_ms,
    };
    let committed = approvals
        .transactions
        .apply_approval(
            organization,
            ApprovalAlarmPublication::WithCommit,
            move |loan| {
                Box::pin(async move {
                    for guarded in floor_guards {
                        let rows = loan.execute_approval_statement(guarded.statement).await?;
                        if !guarded.expect.admits(rows) {
                            return Ok(AuthorizeSessionReattachmentReply::Refused {
                                reason: AuthorizeSessionReattachmentRefusal::NotPermitted {},
                            });
                        }
                    }
                    let now = EngineTime::from_timestamp_millis(clock.now().unix_millis())
                        .ok_or_else(|| {
                            corrupt("actor_session_reattachment_authorizations.applying_at")
                        })?;
                    let mut id_source = ApplyingIds(ids.as_ref());
                    let mut context = Context {
                        now,
                        ids: &mut id_source,
                    };
                    match SessionService::in_transaction(loan)
                        .authorize_reattachment(&actor_owner, request, &mut context)
                        .await
                        .map_err(|failure| {
                            ApprovalApplyFailure::Store(map_session_error(failure))
                        })? {
                        SessionCallOutcome::Answered(reply) => Ok(reply),
                        SessionCallOutcome::Revoked => {
                            Ok(AuthorizeSessionReattachmentReply::Refused {
                                reason: AuthorizeSessionReattachmentRefusal::NotPermitted {},
                            })
                        }
                    }
                })
            },
        )
        .await
        .map_err(settlement_store_failure)?;
    Ok(committed.output)
}

pub(crate) async fn reattach_session<Transactions, Db>(
    delivery: &ApprovalDelivery<Transactions>,
    machine: &ValidatedMachineConnection,
    request: Envelope<OrganizationId, ReattachSession>,
    fill_secret: FillSessionSecret,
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
    let organization = machine.organization_id().clone();
    let request =
        match TargetCheckedCentralCall::<ReattachSessionRpc>::check(&organization, request) {
            Ok(request) => request,
            Err(reason) => return Ok(TypedCallResult::Refused { reason }.into()),
        };
    let machine = machine.clone();
    let clock = delivery.application.clock.clone();
    let ids = delivery.application.ids.clone();
    let result = commit_approval_with_publication(
        delivery.application.transactions.clone(),
        organization,
        ApprovalAlarmPublication::WithCommit,
        move |loan, scope| {
            apply_session_reattach(loan, scope, machine, request, clock, ids, fill_secret)
        },
    )
    .await;
    match result {
        Ok((
            _,
            crate::CommittedApprovalApply {
                output: PendingReattach::Refused(reason),
                ..
            },
        )) => Ok(TypedCallResult::Refused { reason }.into()),
        Ok((
            _,
            crate::CommittedApprovalApply {
                output: PendingReattach::AuthorityLapsed(cause),
                ..
            },
        )) => Ok(TypedCallResult::Refused {
            reason: LinkCallRefusal::AuthorityLapsed { cause },
        }
        .into()),
        Ok((
            proof,
            crate::CommittedApprovalApply {
                output:
                    PendingReattach::Answer {
                        reply,
                        effects,
                        mail_backlog_ready,
                    },
                publication_failure,
            },
        )) => {
            let offers = effects
                .release(&proof)
                .map_err(|_| StoreFailure::AnswerLost)?;
            Ok(CentralCallWork {
                result: match publication_failure {
                    None => Ok(TypedCallResult::Answered { reply: *reply }),
                    Some(reason) => Err(StoreFailure::AlarmUnpublishable { reason }),
                },
                committed_delivery: delivery.after_reply(offers, None),
                completion: None,
                mail_backlog_ready,
            })
        }
        Err(failure) => report_approval_failure(ApprovalDispatchFailure::Transaction(failure)),
    }
}

fn apply_session_reattach<'loan, Transaction, Db>(
    loan: &'loan mut Transaction,
    scope: ApprovalCommitScope,
    machine: ValidatedMachineConnection,
    request: TargetCheckedCentralCall<ReattachSessionRpc>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    fill_secret: FillSessionSecret,
) -> ApprovalTransactionFuture<'loan, PendingReattach>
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
            return Ok(PendingReattach::AuthorityLapsed(cause));
        }
        let organization = machine.organization_id().clone();
        let body = request.into_body();
        let correlation = ReattachSessionRpc::reply_context(&body);
        let now = EngineTime::from_timestamp_millis(sampled.unix_millis())
            .ok_or_else(|| corrupt("actor_machine_sessions.reattach_at"))?;
        let mut session_ids = ApplyingIds(ids.as_ref());
        let mut context = Context {
            now,
            ids: &mut session_ids,
        };
        let outcome = SessionService::in_transaction(loan)
            .reattach(
                &machine,
                body,
                &mut context,
                &mut ApplyingSecrets(fill_secret),
            )
            .await
            .map_err(|failure| ApprovalApplyFailure::Store(map_session_error(failure)))?;
        let SessionCallOutcome::Answered(applied) = outcome else {
            return Ok(PendingReattach::Refused(LinkCallRefusal::CentralFault));
        };
        let checked = ReattachSessionRpc::check_reply(correlation, applied.reply)
            .map_err(|_| corrupt("actor_machine_sessions.reattach_reply"))?;
        let wire_reply = ReattachSessionRpc::into_wire(checked);
        let applying_clock = ApprovalApplyingClock(
            crate::approval_applying_time::observe_applying_time(loan, sampled).await?,
        );
        let mut row_ids = ApprovalApplyingIds(ids.as_ref());
        let reattached = matches!(wire_reply, ReattachSessionReply::Reattached { .. });
        let effects = {
            let mut store = ApprovalStore::new(
                &scope,
                loan,
                &ActorApprovalSessionFacts,
                &applying_clock,
                &mut row_ids,
            );
            if reattached {
                let mut cursor = None;
                loop {
                    match store
                        .recover_machine_notices(&machine, cursor.as_ref())
                        .await?
                    {
                        ApprovalNoticeRecovery::NoneOwed
                        | ApprovalNoticeRecovery::Page { next: None } => break,
                        ApprovalNoticeRecovery::Page { next: Some(next) } => {
                            cursor = Some(next);
                        }
                    }
                }
            }
            store.finish_effects()
        };
        let mail_backlog_ready = match &wire_reply {
            ReattachSessionReply::Reattached {
                central_session_id, ..
            } => Some(MovedSessionBacklog {
                machine_id: machine.machine_id().clone(),
                central_session_id: central_session_id.clone(),
                previous_machine_id: applied.previous_machine_id,
            }),
            ReattachSessionReply::Refused { .. } => None,
        };
        Ok(PendingReattach::Answer {
            reply: Box::new(ReattachSessionRpc::reply(Envelope {
                target: organization,
                body: wire_reply,
            })),
            effects,
            mail_backlog_ready,
        })
    })
}

fn map_session_error(failure: SessionServiceError) -> StoreFailure {
    match failure {
        SessionServiceError::Store(failure) => failure,
        SessionServiceError::SecretUnavailable => StoreFailure::Unavailable,
        SessionServiceError::TimeOutOfRange
        | SessionServiceError::InvalidSessionId
        | SessionServiceError::Machine(_) => corrupt("actor_machine_sessions.reattach"),
    }
}
