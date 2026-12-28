//! The private sign-in link delegates organization work to a scoped runtime.
use crate::identity_contract::{AuthorizationRevision, AuthorizationRevisionAcknowledgement};
use central_storage::StoreFailure;
use fleet_contracts::AuthorizationRevisionFailure;
use fleet_contracts::{
    OrganizationStatementDigestReply, ProvisionOrganization, ProvisionOrganizationResult,
    ReadOrganizationStatementDigest,
};
use std::future::Future;

/// Hosts supply routing to the named organization's runtime; this port does
/// not grant trust or bypass that runtime's admission and commit boundary.
pub trait OrganizationSignInPort: Send + Sync + 'static {
    fn provision(
        &self,
        request: &ProvisionOrganization,
    ) -> impl Future<
        Output = fleet_engine::Answer<
            Result<ProvisionOrganizationResult, fleet_contracts::ProvisionFailure>,
        >,
    > + Send;

    fn digest(
        &self,
        request: &ReadOrganizationStatementDigest,
    ) -> impl Future<
        Output = fleet_engine::Answer<
            Result<OrganizationStatementDigestReply, fleet_contracts::DigestFailure>,
        >,
    > + Send;

    fn revision(
        &self,
        request: &AuthorizationRevision,
    ) -> impl Future<
        Output = fleet_engine::Answer<
            Result<AuthorizationRevisionAcknowledgement, AuthorizationRevisionFailure>,
        >,
    > + Send;

    fn device_login(
        &self,
        request: &fleet_contracts::DecideDeviceLogin,
    ) -> impl Future<
        Output = fleet_engine::Answer<Result<fleet_contracts::DeviceLoginDecision, StoreFailure>>,
    > + Send;
    fn machine_token(
        &self,
        request: &fleet_contracts::DecideMachineToken,
    ) -> impl Future<
        Output = fleet_engine::Answer<Result<fleet_contracts::MachineTokenDecision, StoreFailure>>,
    > + Send;
}
impl<H: fleet_runtime_ports::CentralStore, S: fleet_runtime_ports::WorkspaceStores>
    OrganizationSignInPort for crate::WorkspaceRuntime<H, S>
{
    async fn provision(
        &self,
        request: &ProvisionOrganization,
    ) -> fleet_engine::Answer<Result<ProvisionOrganizationResult, fleet_contracts::ProvisionFailure>>
    {
        let answer = self.provision_organization(request).await;
        fleet_engine::Answer {
            answer,
            after_reply: self.prepare_after_reply().await,
        }
    }
    async fn digest(
        &self,
        request: &ReadOrganizationStatementDigest,
    ) -> fleet_engine::Answer<
        Result<OrganizationStatementDigestReply, fleet_contracts::DigestFailure>,
    > {
        let answer = self.read_statement_digest(request).await;
        fleet_engine::Answer {
            answer,
            after_reply: self.prepare_after_reply().await,
        }
    }
    async fn revision(
        &self,
        request: &AuthorizationRevision,
    ) -> fleet_engine::Answer<
        Result<AuthorizationRevisionAcknowledgement, AuthorizationRevisionFailure>,
    > {
        let answer = self.deliver_authorization_revision(request).await;
        fleet_engine::Answer {
            answer,
            after_reply: self.prepare_after_reply().await,
        }
    }
    async fn device_login(
        &self,
        request: &fleet_contracts::DecideDeviceLogin,
    ) -> fleet_engine::Answer<Result<fleet_contracts::DeviceLoginDecision, StoreFailure>> {
        let answer = self.decide_device_login(request).await;
        fleet_engine::Answer {
            answer,
            after_reply: self.prepare_after_reply().await,
        }
    }
    async fn machine_token(
        &self,
        request: &fleet_contracts::DecideMachineToken,
    ) -> fleet_engine::Answer<Result<fleet_contracts::MachineTokenDecision, StoreFailure>> {
        let answer = self.decide_machine_token(request).await;
        fleet_engine::Answer {
            answer,
            after_reply: self.prepare_after_reply().await,
        }
    }
}
