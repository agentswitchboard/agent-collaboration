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
    ) -> Result<ProvisionOrganizationResult, fleet_contracts::ProvisionFailure> {
        self.central(&request.organization_id)
            .await
            .map_err(|_| fleet_contracts::ProvisionFailure::Unavailable)?
            .provision(request)
            .await
    }

    async fn digest(
        &self,
        request: &ReadOrganizationStatementDigest,
    ) -> Result<OrganizationStatementDigestReply, fleet_contracts::DigestFailure> {
        self.central(&request.organization_id)
            .await
            .map_err(|_| fleet_contracts::DigestFailure::Unavailable)?
            .digest(request)
            .await
    }

    async fn revision(
        &self,
        request: &AuthorizationRevision,
    ) -> Result<AuthorizationRevisionAcknowledgement, AuthorizationRevisionFailure> {
        self.central(request.organization_id())
            .await
            .map_err(|_| AuthorizationRevisionFailure::Unavailable)?
            .revision(request)
            .await
    }

    async fn device_login(
        &self,
        request: &fleet_contracts::DecideDeviceLogin,
    ) -> Result<fleet_contracts::DeviceLoginDecision, StoreFailure> {
        self.central(&request.organization_id)
            .await?
            .device_login(request)
            .await
    }

    async fn machine_token(
        &self,
        request: &fleet_contracts::DecideMachineToken,
    ) -> Result<fleet_contracts::MachineTokenDecision, StoreFailure> {
        self.central(&request.organization_id)
            .await?
            .machine_token(request)
            .await
    }
}

/// The private MCP portal route on the same owner-only listener.
impl collaboration_central_core::McpPortalPort for TokioWorkspaceHost {
    async fn mcp_portal(
        &self,
        organization: fleet_identity_protocol::OrganizationId,
        body: axum::body::Bytes,
    ) -> collaboration_central_core::McpPortalEntryAnswer {
        match self.central(&organization).await {
            Ok(runtime) => runtime.handle_mcp_portal_body(&organization, &body).await,
            Err(_) => collaboration_central_core::McpPortalEntryAnswer::Unavailable,
        }
    }
}
