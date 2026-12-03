//! Live session request admission through the stamped organization loan.
use std::{future::Future, pin::Pin};

use central_engine_model::{Context, EngineTime};
use central_storage::StoreFailure;
use collaboration_central_core::{ValidatedMachineConnection, recheck_lent_link_authority};
use fleet_actor_identity::SessionService;
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

use super::{ApplyingIds, OrganizationLinkDispatcher};
use crate::{OrganizationApprovalTransactions, OrganizationSessionTransactions};

impl<Transactions, Approvals, Db> OrganizationLinkDispatcher<Transactions, Approvals>
where
    Transactions: OrganizationSessionTransactions,
    Approvals: OrganizationApprovalTransactions,
    for<'loan> Approvals::Transaction<'loan>: CentralTransaction<Database = Db>,
    for<'loan> Transactions::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(super) fn plan_person_actor<'call>(
        &'call self,
        organization: &'call OrganizationId,
        person: &'call workspace_ids::PersonId,
        now: EngineTime,
    ) -> collaboration_central_core::PersonActorPlanFuture<'call> {
        let person = person.clone();
        let ids = self.inputs.ids.clone();
        Box::pin(async move {
            let committed = self
                .approvals
                .transactions
                .apply_approval(
                    organization.clone(),
                    crate::ApprovalAlarmPublication::AtDueBatchEnd,
                    move |loan| {
                        Box::pin(async move {
                            let mut ids = ApplyingIds(ids.as_ref());
                            Ok(fleet_actor_identity::PersonActorRepository::new(loan)
                                .plan_for_verified_person(&person, now, &mut ids)
                                .await?)
                        })
                    },
                )
                .await
                .map_err(session_admission_store_failure)?;
            let (actor, statements) = committed.output;
            Ok(collaboration_central_core::ActorIdentityPlan { actor, statements })
        })
    }

    pub(super) fn read_recipient_standing<'call>(
        &'call self,
        organization: &'call OrganizationId,
        address: &'call workspace_ids::SessionRef,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_identity_protocol::SessionRecipientStanding,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    > {
        let address = address.clone();
        Box::pin(async move {
            let committed = self
                .approvals
                .transactions
                .apply_approval(
                    organization.clone(),
                    crate::ApprovalAlarmPublication::AtDueBatchEnd,
                    move |loan| {
                        Box::pin(async move {
                            Ok(SessionService::in_transaction(loan)
                                .recipient_standing(&address)
                                .await?)
                        })
                    },
                )
                .await
                .map_err(session_admission_store_failure)?;
            Ok(committed.output)
        })
    }

    pub(super) fn check_workspace_session<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        claimed: &'call workspace_ids::SessionRef,
        proof: &'call central_link_protocol::SessionRequestProof,
    ) -> collaboration_central_core::SessionAdmissionFuture<'call> {
        use collaboration_central_core::ApplyingRequestFailure;
        use fleet_runtime_ports::workspace_decode_error::corrupt;

        let machine = machine.clone();
        let claimed = claimed.clone();
        let proof = proof.clone();
        let inputs = self.inputs.clone();
        Box::pin(async move {
            // This uses the same stamped organization loan as typed Wake. A
            // proof can confirm a secret but cannot change an engine deadline.
            let committed = self
                .approvals
                .transactions
                .apply_approval(
                    machine.organization_id().clone(),
                    crate::ApprovalAlarmPublication::AtDueBatchEnd,
                    move |loan| {
                        Box::pin(async move {
                            let (sampled, lapse) = recheck_lent_link_authority(
                                loan,
                                machine.attachment_ref(),
                                inputs.clock.as_ref(),
                            )
                            .await?;
                            if let Some(cause) = lapse {
                                return Ok(Err(cause));
                            }
                            let now = EngineTime::from_timestamp_millis(sampled.unix_millis())
                                .ok_or_else(|| {
                                    corrupt("actor_machine_sessions.authentication_time")
                                })?;
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = Context { now, ids: &mut ids };
                            let presented =
                                fleet_identity_protocol::PresentedSessionSecret::Secret {
                                    secret: proof.secret,
                                };
                            let checked = SessionService::in_transaction(loan)
                                .authenticate_link_session(
                                    &machine,
                                    &proof.central_session_id,
                                    &presented,
                                    &claimed,
                                    &mut context,
                                )
                                .await?;
                            Ok(Ok(checked))
                        })
                    },
                )
                .await
                .map_err(session_admission_store_failure)?;
            if let Some(reason) = committed.publication_failure {
                return Err(StoreFailure::AlarmUnpublishable { reason }.into());
            }
            let checked = committed
                .output
                .map_err(ApplyingRequestFailure::Authority)?;
            Ok(match checked {
                Ok(admitted) => Ok(admitted
                    .scoped_session()
                    .session_id
                    .as_str()
                    .parse()
                    .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?),
                Err(reason) => Err(reason),
            })
        })
    }
}

fn session_admission_store_failure(failure: crate::ApprovalTransactionFailure) -> StoreFailure {
    match failure {
        crate::ApprovalTransactionFailure::Store(error)
        | crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Store(error))
        | crate::ApprovalTransactionFailure::RolledBack(
            fleet_approvals::ApprovalApplyFailure::Store(error),
        ) => error,
        crate::ApprovalTransactionFailure::Loan(crate::OrganizationLoanFailure::Wiring(_))
        | crate::ApprovalTransactionFailure::RolledBack(
            fleet_approvals::ApprovalApplyFailure::GuardChanged
            | fleet_approvals::ApprovalApplyFailure::Lifecycle(_),
        ) => {
            fleet_runtime_ports::workspace_decode_error::corrupt("actor_machine_sessions.admission")
        }
    }
}
