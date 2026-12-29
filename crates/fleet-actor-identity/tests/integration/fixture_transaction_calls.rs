//! The fixture's entries that each run one service call in its own
//! transaction, as a host makes it: a session's facts, and what the
//! enrollment-ending transaction runs.
use std::ops::ControlFlow;

use central_engine_model::Context;
use fleet_actor_identity::{
    AuthenticatedRemoteCreateParent, AuthenticatedSession, CentralCreateGrantConsumer,
    RemoteCreateAuthorizationRefusal, SessionAvailability, SessionCallOutcome, SessionService,
    SessionServiceError,
};
use fleet_identity_protocol::{
    EnrollmentId, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    SessionProofRefusal,
};
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use workspace_ids::{CentralSessionId, MachineId, SessionRef, WorkspaceId};

use super::{SessionStoreFixture, SqliteTransaction, time};

impl SessionStoreFixture {
    pub async fn recipient_standing(
        &self,
        address: &SessionRef,
    ) -> Result<fleet_identity_protocol::SessionRecipientStanding, central_storage::StoreFailure>
    {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let standing = SessionService::in_transaction(&mut lent)
                    .recipient_standing(address)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    standing,
                ))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(standing) = result?;
        Ok(standing)
    }

    pub async fn register_with_grants_on(
        &mut self,
        admitted: &ValidatedMachineConnection,
        request: RegisterFleetSession,
        at: i64,
        grants: &dyn CentralCreateGrantConsumer,
    ) -> Result<SessionCallOutcome<RegisterFleetSessionReply>, SessionServiceError> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                match SessionService::in_transaction(&mut lent)
                    .register_with_grants_staged(
                        admitted,
                        request,
                        &mut context,
                        &mut self.secrets,
                        grants,
                    )
                    .await
                {
                    Ok(staged) => Ok(ControlFlow::Continue(staged)),
                    Err(error) => Ok(ControlFlow::Break(error)),
                }
            })
            .await;
        store.close().await;
        match result {
            Ok(ControlFlow::Continue((outcome, commit, _))) => {
                if let Some(commit) = commit {
                    commit.record_committed();
                }
                Ok(outcome)
            }
            Ok(ControlFlow::Break(error)) => Err(error),
            Err(store_error) => Err(SessionServiceError::Store(store_error)),
        }
    }

    pub async fn authorize_parent_remote_create_on(
        &mut self,
        admitted: &ValidatedMachineConnection,
        parent_session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        target_machine_id: &MachineId,
        requested_workspace: Option<WorkspaceId>,
        at: i64,
    ) -> Result<
        Result<AuthenticatedRemoteCreateParent, RemoteCreateAuthorizationRefusal>,
        central_storage::StoreFailure,
    > {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                let decision = SessionService::in_transaction(&mut lent)
                    .authorize_parent_remote_create(
                        admitted,
                        parent_session_id,
                        presented,
                        target_machine_id,
                        requested_workspace,
                        fleet_actor_identity::GrantedSessionKind::Delegate,
                        &mut context,
                    )
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    decision,
                ))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(decision) = result?;
        Ok(decision)
    }

    pub async fn authenticate_link_session(
        &mut self,
        admitted: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: &SessionRef,
        at: i64,
    ) -> Result<Result<AuthenticatedSession, SessionProofRefusal>, central_storage::StoreFailure>
    {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                let decision = SessionService::in_transaction(&mut lent)
                    .authenticate_link_session(
                        admitted,
                        session_id,
                        presented,
                        address,
                        &mut context,
                    )
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    decision,
                ))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(decision) = result?;
        Ok(decision)
    }

    pub async fn start_eligibility(
        &self,
        admitted: &ValidatedMachineConnection,
        proposal: &fleet_identity_protocol::CheckSessionStartEligibility,
    ) -> Result<fleet_identity_protocol::SessionStartEligibility, central_storage::StoreFailure>
    {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let decision = SessionService::in_transaction(&mut lent)
                    .check_session_start_eligibility(
                        admitted,
                        proposal,
                        time(3_000),
                        &fleet_actor_identity::NoCentralCreateGrants,
                    )
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    decision,
                ))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(decision) = result?;
        Ok(decision)
    }

    /// One session facts call in its own transaction for the query budgets.
    pub async fn facts(&self, session_id: &CentralSessionId) -> SessionAvailability {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let facts = SessionService::in_transaction(&mut lent)
                    .session_facts(&self.caller, session_id)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(facts))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(facts) = result.unwrap();
        facts
    }

    pub async fn checked_facts(
        &self,
        session_id: &CentralSessionId,
    ) -> Result<(bool, SessionAvailability), central_storage::StoreFailure> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut service = SessionService::in_transaction(&mut lent);
                let live = service.session_is_live(&self.caller, session_id).await?;
                let facts = service.session_facts(&self.caller, session_id).await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue((
                    live, facts,
                )))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(facts) = result?;
        Ok(facts)
    }

    /// What the enrollment-ending transaction runs once `enrollment` of the
    /// caller's machine has ended.
    pub async fn settle_ended_enrollment(
        &self,
        enrollment: &EnrollmentId,
    ) -> Result<(), central_storage::StoreFailure> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                SessionService::in_transaction(&mut lent)
                    .detach_ended_enrollment(&self.caller.machine_id, enrollment)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(()))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(()) = result?;
        Ok(())
    }
}
