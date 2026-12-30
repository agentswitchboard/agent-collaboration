//! Live session request admission through the stamped organization loan.
use std::{future::Future, pin::Pin};

use central_engine_model::EngineTime;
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
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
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

    pub(super) async fn dispatch_registration(
        &self,
        machine: &ValidatedMachineConnection,
        request: fleet_rpc::Envelope<OrganizationId, fleet_identity_protocol::RegisterFleetSession>,
    ) -> Result<collaboration_central_core::CentralCallWork, StoreFailure> {
        use super::{SessionApplySuccess, session_reply};
        use crate::session_applying_adapters::ApplyingSecrets;
        use central_engine_model::Context;
        use central_link_protocol::{
            TypedCallResult, session_lifecycle_rpc::RegisterFleetSessionRpc,
        };
        use collaboration_central_core::{
            CentralCallWork, dispatch_fallible_correlated_central_call,
        };
        use std::sync::Arc;
        let grants = Arc::clone(&self.pending_create_grants);
        let staged_commit: Arc<std::sync::Mutex<Option<fleet_actor_identity::PendingGrantCommit>>> =
            Arc::new(std::sync::Mutex::new(None));
        let commit_writer = Arc::clone(&staged_commit);
        let consumed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let recorded = consumed.clone();
        let result = self
            .apply::<RegisterFleetSessionRpc>(
                machine,
                request,
                move |request, loan, machine, inputs, time| {
                    Box::pin(async move {
                        dispatch_fallible_correlated_central_call(request, |body| async {
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = Context {
                                now: time,
                                ids: &mut ids,
                            };
                            let mut service = SessionService::in_transaction(loan);
                            let staged = service
                                .register_with_grants_staged(
                                    &machine,
                                    body,
                                    &mut context,
                                    &mut ApplyingSecrets(inputs.fill_secret),
                                    grants.as_ref(),
                                )
                                .await;
                            let (outcome, commit, consumed_admission_approval) = match staged {
                                Ok(pair) => pair,
                                Err(error) => return session_reply(Err(error)),
                            };
                            recorded.store(
                                consumed_admission_approval,
                                std::sync::atomic::Ordering::Release,
                            );
                            if let Some(commit) = commit {
                                *commit_writer
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                    Some(commit);
                            }
                            session_reply(Ok(outcome))
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await;
        if matches!(&result, Ok(TypedCallResult::Answered { .. }))
            && consumed.load(std::sync::atomic::Ordering::Acquire)
        {
            self.approvals
                .live_changes
                .mark_committed(central_link_protocol::LiveTopic::Approvals);
        }
        if let Some(commit) = staged_commit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            match &result {
                Ok(TypedCallResult::Answered { .. }) => commit.record_committed(),
                Err(StoreFailure::AnswerLost) => {} // No second claimant while commit is uncertain.
                Ok(TypedCallResult::Refused { .. }) | Err(_) => commit.record_rolled_back(),
            }
        }
        result.map(CentralCallWork::from)
    }

    pub(super) fn read_recipient_standings_by_ids<'call>(
        &'call self,
        organization: &'call OrganizationId,
        ids: &'call [workspace_ids::CentralSessionId],
    ) -> collaboration_central_core::SessionStandingsFuture<'call> {
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(std::collections::BTreeMap::new());
            }
            let ids = ids.to_vec();
            let committed = self
                .approvals
                .transactions
                .apply_approval(
                    organization.clone(),
                    crate::ApprovalAlarmPublication::AtDueBatchEnd,
                    move |loan| {
                        Box::pin(async move {
                            Ok(SessionService::in_transaction(loan)
                                .recipient_standings_by_ids(&ids)
                                .await?)
                        })
                    },
                )
                .await
                .map_err(session_admission_store_failure)?;
            Ok(committed.output)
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
            // Read proof in the stamped organization loan. The operation that
            // admits it will apply the returned guarded transition.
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
                            let presented =
                                fleet_identity_protocol::PresentedSessionSecret::Secret {
                                    secret: proof.secret,
                                };
                            let checked = SessionService::in_transaction(loan)
                                .plan_link_session(
                                    &machine,
                                    &proof.central_session_id,
                                    &presented,
                                    &claimed,
                                    now,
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
                Ok(admitted) => Ok(collaboration_central_core::CheckedRequestSession::new(
                    admitted
                        .session
                        .scoped_session()
                        .session_id
                        .as_str()
                        .parse()
                        .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?,
                    admitted.confirmation,
                )),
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
