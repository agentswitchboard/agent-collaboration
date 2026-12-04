//! Apply one typed Session call under the organization loan and project settlement.
use crate::{
    OrganizationSessionTransactions, SessionApplyFailure, SessionApplyFault, SessionApplyFuture,
    SessionApplyResult, apply_failure::SessionApplySuccess,
};
use central_engine_model::EngineTime;
use central_link_protocol::{CentralLinkRpc, LinkCallRefusal, TypedCallResult};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallDispatch, TargetCheckedCentralCall, ValidatedMachineConnection,
    recheck_lent_link_authority,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::Envelope;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{future::Future, pin::Pin};

use super::{ApplyingInputs, OrganizationLinkDispatcher};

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
    pub(super) fn apply<'call, R>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        request: Envelope<R::Target, R::Request>,
        dispatch: impl for<'loan, 'connection> FnOnce(
            TargetCheckedCentralCall<R>,
            &'loan mut Transactions::Transaction<'connection>,
            ValidatedMachineConnection,
            ApplyingInputs,
            EngineTime,
        ) -> SessionApplyFuture<'loan>
        + Send
        + 'static,
    ) -> Pin<Box<dyn Future<Output = CentralCallDispatch> + Send + 'call>>
    where
        R: CentralLinkRpc<Target = OrganizationId> + 'static,
    {
        Box::pin(async move {
            let request =
                match TargetCheckedCentralCall::<R>::check(machine.organization_id(), request) {
                    Ok(request) => request,
                    Err(reason) => return Ok(TypedCallResult::Refused { reason }),
                };
            let machine = machine.clone();
            let inputs = self.inputs.clone();
            let result =
                self.transactions
                    .apply(machine.organization_id().clone(), move |loan| {
                        Box::pin(async move {
                            let (time, lapse) = recheck_lent_link_authority(
                                loan,
                                machine.attachment_ref(),
                                inputs.clock.as_ref(),
                            )
                            .await?;
                            if let Some(cause) = lapse {
                                return Ok(SessionApplySuccess::AuthorityLapsed(cause));
                            }
                            let time = EngineTime::from_timestamp_millis(time.unix_millis())
                                .ok_or(SessionApplyFailure::Terminal(
                                    SessionApplyFault::ApplyingClockOutOfRange,
                                ))?;
                            dispatch(request, loan, machine, inputs, time).await
                        })
                    })
                    .await;
            report_application(result)
        })
    }
}

fn report_application(result: SessionApplyResult) -> CentralCallDispatch {
    match result {
        Ok(SessionApplySuccess::Answered(reply)) => Ok(TypedCallResult::Answered { reply: *reply }),
        Ok(SessionApplySuccess::AuthorityLapsed(cause)) => Ok(TypedCallResult::Refused {
            reason: LinkCallRefusal::AuthorityLapsed { cause },
        }),
        Err(SessionApplyFailure::SessionProofNotAccepted) => Ok(TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }),
        Err(SessionApplyFailure::Store(failure)) => Err(failure),
        Err(failure @ SessionApplyFailure::EntropyUnavailable) => {
            tracing::warn!(?failure, "session call could not get secure entropy");
            Err(StoreFailure::Unavailable)
        }
        Err(SessionApplyFailure::Wiring(fault)) => {
            tracing::error!(?fault, "session transaction owner did not match admission");
            Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "signin_organization_identity.id",
            ))
        }
        Err(SessionApplyFailure::Terminal(fault)) => {
            tracing::error!(?fault, "session call rolled back");
            Ok(TypedCallResult::Refused {
                reason: LinkCallRefusal::CentralFault,
            })
        }
    }
}
