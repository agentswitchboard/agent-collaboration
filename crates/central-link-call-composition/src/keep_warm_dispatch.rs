//! Dispatch `CentralCall::KeepWarmCommand` through `OrganizationLinkDispatcher`.

use super::{ApplyingIds, OrganizationLinkDispatcher};
use crate::{
    OrganizationSessionTransactions, SessionApplyFailure, apply_failure::SessionApplySuccess,
};
use central_engine_model::Context;
use central_link_protocol::keep_warm_rpc::{KeepWarmCallRequest, KeepWarmCommandRpc};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, ValidatedMachineConnection, apply_keep_warm_command,
    apply_keep_warm_for_registered_session, dispatch_fallible_correlated_central_call,
};
use fleet_actor_identity::SessionService;
use fleet_identity_protocol::{OrganizationId, PresentedSessionSecret};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::Envelope;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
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
            self.apply::<KeepWarmCommandRpc>(
                machine,
                request,
                |request, loan, machine, inputs, time| {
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
                                        return Err(SessionApplyFailure::SessionProofNotAccepted);
                                    }
                                    apply_keep_warm_command(
                                        loan,
                                        &session_id,
                                        operation,
                                        time,
                                        inputs.ids.as_ref(),
                                    )
                                    .await
                                    .map_err(SessionApplyFailure::Store)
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
            .await
            .map(CentralCallWork::from)
        })
    }
}
