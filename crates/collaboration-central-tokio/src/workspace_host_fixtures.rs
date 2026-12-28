//! The native host's test-support controls: fixture stores, the fleet registry, fixture link calls,
//! and read-only observations of already opened organizations.

use super::{NativeFleetRegistry, ObjectStorage, TokioWorkspaceHost};
use central_link_protocol::MacLinkRpc;
use central_storage::StoreFailure;
use collaboration_central_core::MacCallResult;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use std::sync::Arc;
use workspace_ids::MachineId;
use workspace_model::WorkspaceId;

impl TokioWorkspaceHost {
    /// Samples the same socket registry that receives live mail delivery hints.
    pub fn fixture_machine_connected(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
    ) -> bool {
        self.push_registry.is_connected(organization, machine)
    }

    /// The open owning store of one Workspace, so a crash-cut case can hold its batch.
    pub async fn fixture_workspace_storage(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<Arc<ObjectStorage>, StoreFailure> {
        self.stores.store(workspace).await
    }

    /// The host's fleet registry, so a ticket case can stage a signing key through custody.
    pub fn fixture_fleet_registry(&self) -> Arc<NativeFleetRegistry> {
        self.fleet_registry.clone()
    }

    pub(crate) fn with_fixture_link_calls(mut self) -> Self {
        self.fixture_link_calls = true;
        self
    }

    /// Invoke `SessionService::list_sessions` (`SessionList`) on an organization's owning SQLite
    /// transaction to prove Workspace bot internal sessions never appear in machine session lists.
    pub async fn list_registered_sessions_for_test(
        &self,
        organization: &OrganizationId,
    ) -> Result<Vec<workspace_ids::CentralSessionId>, StoreFailure> {
        let runtime = self.central(organization).await?;
        let now_ms = runtime_primitives::Clock::now(self.clock.as_ref()).unix_millis();
        runtime
            .runtime()
            .statement_host()
            .list_registered_sessions_for_test(organization, now_ms)
            .await
    }

    pub async fn fixture_call_machine<R: MacLinkRpc>(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        request: Envelope<R::Target, R::Request>,
    ) -> MacCallResult<R> {
        let target = request.target.clone();
        self.call_raw_machine::<R>(organization, machine, &target, R::request(request))
            .await
    }

    /// Reads an already opened fixture organization without creating a store.
    pub async fn observe_signin_organization(
        &self,
        organization: &OrganizationId,
    ) -> Result<collaboration_central_core::signin_test_observation::SignInObservation, StoreFailure>
    {
        use collaboration_central_core::signin_test_observation::{
            SignInObservation, observe_signin_organization,
        };
        let runtime = self.orgs.lock().await.get(organization).cloned();
        match runtime {
            Some(runtime) => {
                observe_signin_organization(runtime.runtime().statement_host(), organization).await
            }
            None => Ok(SignInObservation::nothing_stored()),
        }
    }

    /// Whether an approval delivery deadline task is still tracked.
    pub fn approval_delivery_is_tracked(&self) -> bool {
        self.approval_deadline_tasks.tracked()
    }

    pub async fn fixture_decide_approval(
        &self,
        organization: &OrganizationId,
        decision: collaboration_central_core::FixtureApprovalDecision,
    ) -> Result<(), StoreFailure> {
        let runtime = self
            .orgs
            .lock()
            .await
            .get(organization)
            .cloned()
            .ok_or(StoreFailure::Unavailable)?;
        if let Some(completion) = runtime.fixture_decide_approval(decision).await? {
            self.approval_deadline_tasks.schedule(completion);
        }
        Ok(())
    }
}
