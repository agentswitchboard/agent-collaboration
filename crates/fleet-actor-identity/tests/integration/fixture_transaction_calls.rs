//! The fixture's entries that each run one service call in its own
//! transaction, as a host makes it: a session's facts, and what the
//! enrollment-ending transaction runs.
use std::ops::ControlFlow;

use central_engine_model::Context;
use fleet_actor_identity::{AuthenticatedSession, SessionAvailability, SessionService};
use fleet_identity_protocol::{EnrollmentId, PresentedSessionSecret, SessionProofRefusal};
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use workspace_ids::{CentralSessionId, SessionRef};

use super::{SessionStoreFixture, SqliteTransaction, time};

impl SessionStoreFixture {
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

    /// One `session_facts` call in its own transaction, as a host makes it;
    /// the query budgets measure exactly this call's reads.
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
                    .settle_ended_enrollment(&self.caller.machine_id, enrollment)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(()))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(()) = result?;
        Ok(())
    }
}
