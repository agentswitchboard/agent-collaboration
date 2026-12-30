//! Sign-in port implementation for [`TokioWorkspaceHost`].

use super::TokioWorkspaceHost;
use central_storage::StoreFailure;
use collaboration_central_core::{
    OrganizationSignInPort,
    identity_contract::{AuthorizationRevision, AuthorizationRevisionAcknowledgement},
};
use fleet_contracts::{
    AuthorizationRevisionFailure, OrganizationStatementDigestReply, ProvisionOrganization,
    ProvisionOrganizationResult, ReadOrganizationStatementDigest,
};

impl OrganizationSignInPort for TokioWorkspaceHost {
    async fn provision(
        &self,
        request: &ProvisionOrganization,
    ) -> fleet_engine::Answer<Result<ProvisionOrganizationResult, fleet_contracts::ProvisionFailure>>
    {
        match self.central(&request.organization_id).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.provision(request).await
            }
            Err(_) => {
                fleet_engine::Answer::plain(Err(fleet_contracts::ProvisionFailure::Unavailable))
            }
        }
    }

    async fn digest(
        &self,
        request: &ReadOrganizationStatementDigest,
    ) -> fleet_engine::Answer<
        Result<OrganizationStatementDigestReply, fleet_contracts::DigestFailure>,
    > {
        match self.central(&request.organization_id).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.digest(request).await
            }
            Err(_) => fleet_engine::Answer::plain(Err(fleet_contracts::DigestFailure::Unavailable)),
        }
    }

    async fn revision(
        &self,
        request: &AuthorizationRevision,
    ) -> fleet_engine::Answer<
        Result<AuthorizationRevisionAcknowledgement, AuthorizationRevisionFailure>,
    > {
        match self.central(request.organization_id()).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.revision(request).await
            }
            Err(_) => fleet_engine::Answer::plain(Err(AuthorizationRevisionFailure::Unavailable)),
        }
    }

    async fn device_login(
        &self,
        request: &fleet_contracts::DecideDeviceLogin,
    ) -> fleet_engine::Answer<Result<fleet_contracts::DeviceLoginDecision, StoreFailure>> {
        match self.central(&request.organization_id).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.device_login(request).await
            }
            Err(error) => fleet_engine::Answer::plain(Err(error)),
        }
    }

    async fn machine_token(
        &self,
        request: &fleet_contracts::DecideMachineToken,
    ) -> fleet_engine::Answer<Result<fleet_contracts::MachineTokenDecision, StoreFailure>> {
        match self.central(&request.organization_id).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.machine_token(request).await
            }
            Err(error) => fleet_engine::Answer::plain(Err(error)),
        }
    }
}

/// The private MCP portal route on the same owner-only listener.
impl collaboration_central_core::McpPortalPort for TokioWorkspaceHost {
    async fn mcp_portal(
        &self,
        organization: fleet_identity_protocol::OrganizationId,
        body: axum::body::Bytes,
    ) -> fleet_engine::Answer<collaboration_central_core::McpPortalEntryAnswer> {
        match self.central(&organization).await {
            Ok(runtime) => {
                let _scope = runtime.live_change_scope();
                runtime.handle_mcp_portal_body(&organization, &body).await
            }
            Err(_) => fleet_engine::Answer::plain(
                collaboration_central_core::McpPortalEntryAnswer::Unavailable,
            ),
        }
    }
}
