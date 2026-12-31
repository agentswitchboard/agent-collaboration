//! Dispatch `CentralCall::KeepWarmCommand` through `OrganizationLinkDispatcher`.

use super::{ApplyingIds, OrganizationLinkDispatcher};
use crate::{
    OrganizationSessionTransactions, SessionApplyFailure, apply_failure::SessionApplySuccess,
};
use central_engine_model::Context;
use central_link_protocol::keep_warm_rpc::{KeepWarmCallRequest, KeepWarmCommandRpc};
use central_link_protocol::{
    MachineChangeTopic,
    keep_warm_rpc::{KeepWarmAnswer, KeepWarmOperation, KeepWarmResult, KeepWarmScopeWire},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, ValidatedMachineConnection, apply_keep_warm_command,
    apply_keep_warm_for_registered_session, dispatch_fallible_correlated_central_call,
};
use collaboration_central_core::{CommittedMachineChangeNotice, MachineChangeTarget};
use fleet_actor_identity::SessionService;
use fleet_identity_protocol::{OrganizationId, PresentedSessionSecret};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::Envelope;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::{Arc, OnceLock};
use std::{future::Future, pin::Pin};

impl<Transactions, Approvals, Db> OrganizationLinkDispatcher<Transactions, Approvals>
where
    Transactions: OrganizationSessionTransactions,
    Approvals: Send + Sync,
    for<'loan> Transactions::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(super) fn dispatch_keep_warm_command<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        request: Envelope<OrganizationId, KeepWarmCallRequest>,
    ) -> Pin<Box<dyn Future<Output = Result<CentralCallWork, StoreFailure>> + Send + 'call>> {
        Box::pin(async move {
            // The session transaction returns only the wire answer. Keep its resolved
            // destination local to this call until the transaction owner confirms commit.
            let pending = Arc::new(OnceLock::new());
            let change = pending.clone();
            let result = self
                .apply::<KeepWarmCommandRpc>(
                    machine,
                    request,
                    move |request, loan, machine, inputs, time| {
                        Box::pin(async move {
                            dispatch_fallible_correlated_central_call(request, |body| async {
                                match body {
                                    KeepWarmCallRequest::Session {
                                        session_id,
                                        secret,
                                        operation,
                                    } => {
                                        let proof = PresentedSessionSecret::Secret { secret };
                                        let mut session_ids = ApplyingIds(inputs.ids.as_ref());
                                        let mut context = Context {
                                            now: time,
                                            ids: &mut session_ids,
                                        };
                                        let admitted = SessionService::in_transaction(loan)
                                            .authenticate_live_session(
                                                &machine,
                                                &session_id,
                                                &proof,
                                                &mut context,
                                            )
                                            .await?;
                                        if admitted.is_none() {
                                            return Err(
                                                SessionApplyFailure::SessionProofNotAccepted,
                                            );
                                        }
                                        let scope = changed_scope(&operation, &session_id);
                                        let reply = apply_keep_warm_command(
                                            loan,
                                            &session_id,
                                            operation,
                                            time,
                                            inputs.ids.as_ref(),
                                        )
                                        .await
                                        .map_err(SessionApplyFailure::Store)?;
                                        if let Some(scope) = scope
                                            && policy_changed(&reply.result)
                                        {
                                            let owner = match &scope {
                                                KeepWarmScopeWire::Session { id }
                                                    if id != &session_id =>
                                                {
                                                    SessionService::in_transaction(loan)
                                                        .lookup_registered_session_by_id(
                                                            machine.organization_id(),
                                                            id,
                                                        )
                                                        .await?
                                                        .ok_or(StoreFailure::Unavailable)?
                                                        .address
                                                        .machine_id
                                                }
                                                _ => machine.machine_id().clone(),
                                            };
                                            let _ = change.set(policy_notice(
                                                machine.organization_id().clone(),
                                                scope,
                                                owner,
                                            ));
                                        }
                                        Ok(reply)
                                    }
                                    KeepWarmCallRequest::ResolveForRegisteredSession {
                                        session_id,
                                        model,
                                    } => apply_keep_warm_for_registered_session(
                                        loan,
                                        machine.machine_id(),
                                        session_id,
                                        model,
                                    )
                                    .await
                                    .map_err(SessionApplyFailure::Store),
                                }
                            })
                            .await
                            .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                        })
                    },
                )
                .await?;
            let mut work = CentralCallWork::from(result);
            if matches!(
                &work.result,
                Ok(central_link_protocol::TypedCallResult::Answered { .. })
            ) && let Some(notice) = pending.get()
            {
                work.machine_change_notices.push(notice.clone());
            }
            Ok(work)
        })
    }
}

fn changed_scope(
    operation: &KeepWarmOperation,
    caller: &workspace_ids::CentralSessionId,
) -> Option<KeepWarmScopeWire> {
    match operation {
        KeepWarmOperation::Set { scope, .. } | KeepWarmOperation::Clear { scope, .. } => {
            Some(scope.clone())
        }
        KeepWarmOperation::SetSessionToggle { .. } => {
            Some(KeepWarmScopeWire::Session { id: caller.clone() })
        }
        KeepWarmOperation::ResolveEffective { .. } | KeepWarmOperation::List { .. } => None,
    }
}

fn policy_changed(result: &KeepWarmResult) -> bool {
    matches!(
        result,
        KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set { .. }
                | KeepWarmAnswer::Cleared { cleared: true }
                | KeepWarmAnswer::SessionToggle { .. }
        }
    )
}

fn policy_notice(
    organization_id: OrganizationId,
    scope: KeepWarmScopeWire,
    session_machine: workspace_ids::MachineId,
) -> CommittedMachineChangeNotice {
    let (machine, workspace_id, session_id) = match scope {
        KeepWarmScopeWire::Org { .. } => (None, None, None),
        KeepWarmScopeWire::Workspace { id } => (None, Some(id), None),
        KeepWarmScopeWire::Machine { id } => (Some(id), None, None),
        KeepWarmScopeWire::Session { id } => (Some(session_machine), None, Some(id)),
    };
    let target = match machine {
        Some(machine_id) => MachineChangeTarget::Machine {
            organization_id,
            machine_id,
            enrollment_id: None,
        },
        None => MachineChangeTarget::OrganizationMachines { organization_id },
    };
    CommittedMachineChangeNotice {
        target,
        topic: MachineChangeTopic::KeepWarmPolicy {
            workspace_id,
            session_id,
        },
    }
}
