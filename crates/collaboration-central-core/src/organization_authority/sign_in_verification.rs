//! An organization's injected checks against the sign-in service's keys: its
//! organization stamp, web and CLI person bearers, machine access tokens
//! and workspace MCP portal callers.
use crate::central_link_gate::CentralLinkRoute;
use crate::person_request::{PersonRequestRefusal, PersonRequestVerifier};
use fleet_contracts::FleetOrganizationStatementRefusal;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::Es256Verification;
use fleet_runtime_ports::{IssuerKeySource, MlDsa65Verification};
use fleet_signin::machine_token::{
    MachineTokenRefusal, MachineTokenVerifier, VerifiedMachineToken,
};
use fleet_signin::mcp_portal_token::{
    McpPortalTokenRefusal, McpPortalTokenVerifier, VerifiedMcpPortalToken,
};
use fleet_signin::organization_authority::{
    FleetOrganizationStatementVerifier, StoredStatementFacts, VerifiedFleetOrganizationStatement,
};
use fleet_signin::person_proof::{PersonClientType, PersonLinkExpectation};
use futures_util::future::BoxFuture;
use http::StatusCode;
use std::sync::Arc;
use workspace_ids::WorkspaceId;

/// The configured audiences of the web and CLI person bearers.
#[derive(Clone, Debug)]
pub struct PersonLinkAudiences {
    pub web: String,
    pub cli: String,
}

impl PersonLinkAudiences {
    #[must_use]
    pub fn from_settings(settings: &crate::SignInTrustSettings) -> Self {
        Self {
            web: settings.web_link_audience.clone(),
            cli: settings.cli_link_audience.clone(),
        }
    }
}

/// Hosts build one per organization runtime, bound to that organization, the
/// sign-in issuer and audiences, its published keys and the host's crypto.
pub trait SignInVerification: fleet_signin::StampVerification + 'static {
    /// Checks a person bearer presented on `client`'s route for `organization`.
    fn verify_person_link<'a>(
        &'a self,
        token: &'a str,
        client: PersonClientType,
        organization: &'a OrganizationId,
    ) -> BoxFuture<'a, Result<fleet_signin::person_proof::CheckedPersonLink, PersonRequestRefusal>>
    {
        let _ = (token, client, organization);
        Box::pin(async { Err(PersonRequestRefusal::Audience) })
    }

    fn verify_machine_token<'a>(
        &'a self,
        token: &'a str,
        expected_organization: Option<&'a OrganizationId>,
    ) -> BoxFuture<'a, Result<VerifiedMachineToken, MachineTokenRefusal>> {
        let _ = (token, expected_organization);
        Box::pin(async { Err(MachineTokenRefusal::Unavailable) })
    }

    fn verify_mcp_portal_token<'a>(
        &'a self,
        _token: &'a str,
        _organization: &'a OrganizationId,
        _workspace: &'a WorkspaceId,
    ) -> BoxFuture<'a, Result<VerifiedMcpPortalToken, McpPortalTokenRefusal>> {
        Box::pin(std::future::ready(Err(McpPortalTokenRefusal::Unconfigured)))
    }

    /// Origin recorded for writes made by the sign-in authority for a person.
    fn sign_in_service(&self) -> Option<message_board::ServiceId>;

    #[cfg(feature = "test-support")]
    fn fail_next_issuer_cache(&self, _operation: fleet_signin::IssuerCacheOperation) -> bool {
        false
    }
}

/// All token profiles share the configured issuer keys and host crypto.
pub struct SignInVerifiers<Ml, Es, StatementKeys, PersonKeys> {
    pub statements: FleetOrganizationStatementVerifier<Ml, StatementKeys>,
    pub persons: PersonRequestVerifier<Ml, Es, PersonKeys>,
    pub machines: MachineTokenVerifier<Ml, PersonKeys>,
    portal: McpPortalTokenVerifier<Ml, PersonKeys>,
    pub sign_in_service: Option<message_board::ServiceId>,
    link_audiences: PersonLinkAudiences,
    #[cfg(feature = "test-support")]
    issuer_cache: Arc<fleet_signin::IssuerKeyCache>,
}

impl<Ml, Es, StatementKeys, PersonKeys> SignInVerifiers<Ml, Es, StatementKeys, PersonKeys> {
    /// Build the verifier set while Core owns its feature-dependent test hooks.
    #[must_use]
    pub fn from_host_verifiers(
        statements: FleetOrganizationStatementVerifier<Ml, StatementKeys>,
        persons: PersonRequestVerifier<Ml, Es, PersonKeys>,
        machines: MachineTokenVerifier<Ml, PersonKeys>,
        portal: McpPortalTokenVerifier<Ml, PersonKeys>,
        sign_in_service: Option<message_board::ServiceId>,
        issuer_cache: &Arc<fleet_signin::IssuerKeyCache>,
        link_audiences: PersonLinkAudiences,
    ) -> Self {
        #[cfg(not(feature = "test-support"))]
        let _ = issuer_cache;
        Self {
            statements,
            persons,
            machines,
            portal,
            sign_in_service,
            link_audiences,
            #[cfg(feature = "test-support")]
            issuer_cache: Arc::clone(issuer_cache),
        }
    }
}

impl<Ml, Es, StatementKeys, PersonKeys> fleet_signin::StampVerification
    for SignInVerifiers<Ml, Es, StatementKeys, PersonKeys>
where
    Ml: MlDsa65Verification,
    Es: Es256Verification,
    StatementKeys: IssuerKeySource + 'static,
    PersonKeys: IssuerKeySource + 'static,
{
    fn verify_statement<'a>(
        &'a self,
        statement: &'a str,
    ) -> BoxFuture<'a, Result<VerifiedFleetOrganizationStatement, FleetOrganizationStatementRefusal>>
    {
        Box::pin(async {
            self.statements
                .verify(statement)
                .await
                .map_err(FleetOrganizationStatementRefusal::from)
        })
    }

    fn verify_stored_statement_facts<'a>(
        &'a self,
        statement: &'a str,
    ) -> BoxFuture<'a, Result<StoredStatementFacts, fleet_signin::StoredStampVerificationFailure>>
    {
        Box::pin(async {
            self.statements
                .verify_stored_statement_facts(statement)
                .await
                .map_err(fleet_signin::StoredStampVerificationFailure::Verification)
        })
    }
}

impl<Ml, Es, StatementKeys, PersonKeys> SignInVerification
    for SignInVerifiers<Ml, Es, StatementKeys, PersonKeys>
where
    Ml: MlDsa65Verification,
    Es: Es256Verification,
    StatementKeys: IssuerKeySource + 'static,
    PersonKeys: IssuerKeySource + 'static,
{
    fn verify_person_link<'a>(
        &'a self,
        token: &'a str,
        client: PersonClientType,
        organization: &'a OrganizationId,
    ) -> BoxFuture<'a, Result<fleet_signin::person_proof::CheckedPersonLink, PersonRequestRefusal>>
    {
        Box::pin(async move {
            let audience = match client {
                PersonClientType::Web => &self.link_audiences.web,
                PersonClientType::Cli | PersonClientType::TuiGateway => &self.link_audiences.cli,
            };
            self.persons
                .verify_person_link(
                    token,
                    PersonLinkExpectation {
                        client_type: client,
                        audience,
                        organization,
                    },
                )
                .await
        })
    }

    fn verify_machine_token<'a>(
        &'a self,
        token: &'a str,
        expected_organization: Option<&'a OrganizationId>,
    ) -> BoxFuture<'a, Result<VerifiedMachineToken, MachineTokenRefusal>> {
        Box::pin(self.machines.verify(token, expected_organization))
    }

    fn verify_mcp_portal_token<'a>(
        &'a self,
        token: &'a str,
        organization: &'a OrganizationId,
        workspace: &'a WorkspaceId,
    ) -> BoxFuture<'a, Result<VerifiedMcpPortalToken, McpPortalTokenRefusal>> {
        Box::pin(self.portal.verify(token, organization, workspace))
    }

    #[cfg(feature = "test-support")]
    fn fail_next_issuer_cache(&self, operation: fleet_signin::IssuerCacheOperation) -> bool {
        self.issuer_cache.fail_next(operation);
        true
    }

    fn sign_in_service(&self) -> Option<message_board::ServiceId> {
        self.sign_in_service.clone()
    }
}

impl dyn SignInVerification {
    /// Verify the bearer before opening an organization, returning its millisecond deadline.
    pub async fn verify_public_link(
        &self,
        route: CentralLinkRoute,
        token: &str,
        organization: &OrganizationId,
    ) -> Result<i64, StatusCode> {
        use PersonRequestRefusal as Refusal;
        match route.client_type() {
            Some(client) => match self.verify_person_link(token, client, organization).await {
                Ok(verified) => Ok(verified.upgrade_expires_at_ms()),
                Err(Refusal::IssuerKey | Refusal::VerificationUnavailable | Refusal::Policy) => {
                    Err(StatusCode::SERVICE_UNAVAILABLE)
                }
                Err(
                    Refusal::DpopRequired
                    | Refusal::MalformedJwt
                    | Refusal::UnsupportedHeader
                    | Refusal::TokenSignature
                    | Refusal::ProofSignature
                    | Refusal::PersonClaims
                    | Refusal::Issuer
                    | Refusal::Audience
                    | Refusal::Profile
                    | Refusal::ExpiryBounds
                    | Refusal::Expired
                    | Refusal::ProofKey
                    | Refusal::KeyBinding
                    | Refusal::Method
                    | Refusal::Target
                    | Refusal::ProofTime
                    | Refusal::RequestTime
                    | Refusal::RequestId
                    | Refusal::TokenHash
                    | Refusal::OperationBody
                    | Refusal::Intent
                    | Refusal::OrganizationMismatch,
                ) => Err(StatusCode::UNAUTHORIZED),
            },
            None => match self.verify_machine_token(token, Some(organization)).await {
                Ok(verified) => Ok(verified.effective_expires_at().0 * 1000),
                Err(MachineTokenRefusal::Rejected | MachineTokenRefusal::WrongOrganization) => {
                    Err(StatusCode::UNAUTHORIZED)
                }
                Err(MachineTokenRefusal::Unavailable) => Err(StatusCode::SERVICE_UNAVAILABLE),
            },
        }
    }
}
