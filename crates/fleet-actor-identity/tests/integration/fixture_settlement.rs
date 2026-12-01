//! The fixture's entry to what the enrollment-ending transaction runs.
use std::ops::ControlFlow;

use fleet_actor_identity::SessionService;
use fleet_identity_protocol::EnrollmentId;

use super::{SessionStoreFixture, SqliteTransaction};

impl SessionStoreFixture {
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
