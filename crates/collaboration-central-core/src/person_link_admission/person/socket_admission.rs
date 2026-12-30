//! Admit a signed bearer and pin a physical socket to the current floors.
use super::{PersonLinkAdmission, PersonLinkFloors, PersonSocketRegistration};
use crate::{WorkspaceRuntime, organization_authority::SignInVerification};
use central_person_link::PersonSocketAttachment;
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::{
    person_link_token_store::claim_person_link_token,
    person_proof::{PersonClientType, PersonRequestRefusal},
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Admits a bearer presented on `client`'s route: its signature and claims,
    /// then the live floors, then its one use. A bearer is recorded as used only
    /// once central can judge the organization, so a 503 never spends it.
    pub async fn admit_person_link(
        &self,
        client: PersonClientType,
        token: &str,
    ) -> Result<PersonLinkAdmission, StoreFailure> {
        let check = self
            .signin_authority
            .check()
            .ok_or(StoreFailure::Unavailable)?;
        self.admit_person_link_with_verifier(client, token, check.as_ref())
            .await
    }

    /// Reverify the upgrade inside admission with the host's request-scoped verifier.
    pub async fn admit_person_link_with_verifier(
        &self,
        client: PersonClientType,
        token: &str,
        check: &dyn SignInVerification,
    ) -> Result<PersonLinkAdmission, StoreFailure> {
        let checked = match check
            .verify_person_link(token, client, self.execution.organization())
            .await
        {
            Ok(checked) => checked,
            Err(PersonRequestRefusal::VerificationUnavailable | PersonRequestRefusal::Policy) => {
                return Err(StoreFailure::Unavailable);
            }
            Err(_) => return Ok(PersonLinkAdmission::Refused),
        };
        let _turn = self.execution.take_central_turn().await;
        let (organization, person) = match self
            .person_link_floors(&checked.facts().organization_id, &checked.facts().person_id)
            .await?
        {
            PersonLinkFloors::Ready(organization, person) => (organization, person),
            PersonLinkFloors::PersonRefused => return Ok(PersonLinkAdmission::Refused),
            // Central cannot judge anyone in this organization yet; sign-in's
            // guard recovers on this, not on a refusal.
            PersonLinkFloors::OrganizationUnavailable => return Err(StoreFailure::Unavailable),
        };
        let now = self.execution.clock().now().unix_millis();
        let Some(connection) = PersonSocketAttachment::admit(
            &checked,
            self.execution.organization(),
            now,
            &organization,
            &person,
            self.execution.ids().new_id(),
        ) else {
            return Ok(PersonLinkAdmission::Refused);
        };
        // Prune and claim in one batch, still inside this organization turn.
        let statements =
            claim_person_link_token(checked.token_id(), checked.token_expires_at_ms(), now)?;
        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements: statements.into(),
                alarm: AlarmUpdate::Unchanged,
            })
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(PersonLinkAdmission::Admitted(connection)),
            // The bearer was already used: a replay, refused like any other bearer.
            BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. } => {
                Ok(PersonLinkAdmission::Refused)
            }
            BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
        }
    }

    /// Register the physical socket under the same turn that advances a revision.
    pub async fn register_person_socket<T>(
        &self,
        connection: &PersonSocketAttachment,
        register: impl FnOnce() -> T,
    ) -> Result<PersonSocketRegistration<T>, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonSocketRegistration::Stale);
        }
        Ok(PersonSocketRegistration::Registered(register()))
    }
}
