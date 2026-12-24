//! A human's short-lived grant for one account ceremony. Central checks the
//! live connector scope and consumes the grant with the account mutation.
use crate::{IssuerSignatureVerifier, mcp_token_wire::McpSignedToken};
use fleet_contracts::IssuerSignatureRefusal;
use fleet_identity_protocol::{OrganizationId, UnixSeconds};
use fleet_runtime_ports::{
    Clock, Ed25519Verification, IssuerKeySource, SignatureValidity, canonical_uuid_v7,
};
use serde::{Deserialize, Deserializer};
use std::sync::Arc;
use workspace_ids::{PersonId, WorkspaceId};

pub const MCP_CONNECT_GRANT_AUDIENCE: &str = "switchboard-mcp-connect";
pub const MCP_CONNECT_GRANT_PROFILE: &str = "mcp-connect-grant";
pub const MCP_CONNECT_GRANT_TYPE: &str = "at+jwt";
pub const MCP_CONNECT_GRANT_LIFETIME_SECONDS: i64 = 60;
pub const MCP_CONNECT_GRANT_ISSUED_AT_SKEW_SECONDS: i64 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum McpConnectGrantRefusal {
    #[error("connect grant rejected")]
    Rejected,
    #[error("connect grant belongs to another organization")]
    WrongOrganization,
    #[error("connect grant belongs to another person")]
    WrongPerson,
    #[error("connect grant verification unavailable")]
    Unavailable,
}

#[derive(Debug, Eq, PartialEq)]
pub struct VerifiedMcpConnectGrant {
    jti: String,
    person_id: PersonId,
    session_id: String,
    organization_id: OrganizationId,
    workspace_id: Option<WorkspaceId>,
    expires_at: UnixSeconds,
}

impl VerifiedMcpConnectGrant {
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_test(
        jti: uuid::Uuid,
        person_id: PersonId,
        organization_id: OrganizationId,
        workspace_id: Option<WorkspaceId>,
        expires_at: UnixSeconds,
    ) -> Self {
        Self {
            jti: jti.to_string(),
            person_id,
            organization_id,
            workspace_id,
            session_id: "019f0000-0000-7000-8000-00000000c719".into(),
            expires_at,
        }
    }

    #[must_use]
    pub fn jti(&self) -> &str {
        &self.jti
    }
    #[must_use]
    pub fn person_id(&self) -> &PersonId {
        &self.person_id
    }
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    #[must_use]
    pub fn organization_id(&self) -> &OrganizationId {
        &self.organization_id
    }
    #[must_use]
    pub fn workspace_id(&self) -> Option<&WorkspaceId> {
        self.workspace_id.as_ref()
    }
    #[must_use]
    pub fn expires_at(&self) -> UnixSeconds {
        self.expires_at
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectGrantClaims {
    iss: String,
    aud: String,
    token_profile: String,
    sub: String,
    sid: String,
    iat: UnixSeconds,
    exp: UnixSeconds,
    jti: String,
    organization_id: OrganizationId,
    #[serde(default, deserialize_with = "present_workspace")]
    workspace_id: Option<WorkspaceId>,
}

fn present_workspace<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<WorkspaceId>, D::Error> {
    WorkspaceId::deserialize(decoder).map(Some)
}

fn valid_window(iat: UnixSeconds, exp: UnixSeconds, now: i64) -> bool {
    exp.0 - iat.0 == MCP_CONNECT_GRANT_LIFETIME_SECONDS
        && iat.0 <= now + MCP_CONNECT_GRANT_ISSUED_AT_SKEW_SECONDS
        && now < exp.0
}

pub struct McpConnectGrantVerifier<Ed, Keys> {
    signatures: IssuerSignatureVerifier<Ed, Keys>,
    clock: Arc<dyn Clock>,
    issuer: String,
}

impl<Ed: Ed25519Verification, Keys: IssuerKeySource> McpConnectGrantVerifier<Ed, Keys> {
    #[must_use]
    pub fn new(
        signatures: IssuerSignatureVerifier<Ed, Keys>,
        clock: Arc<dyn Clock>,
        issuer: String,
    ) -> Self {
        Self {
            signatures,
            clock,
            issuer,
        }
    }

    pub async fn verify(
        &self,
        token: &str,
        organization: &OrganizationId,
        person: &PersonId,
    ) -> Result<VerifiedMcpConnectGrant, McpConnectGrantRefusal> {
        use McpConnectGrantRefusal::{Rejected, Unavailable, WrongOrganization, WrongPerson};
        if self.issuer.is_empty() {
            return Err(Unavailable);
        }
        let signed = McpSignedToken::<ConnectGrantClaims>::parse(token, MCP_CONNECT_GRANT_TYPE)
            .ok_or(Rejected)?;
        let claims = signed.claims;
        let now = self.clock.now().unix_millis().div_euclid(1000);
        if claims.iss != self.issuer
            || url::Url::parse(&claims.iss).is_err()
            || claims.aud != MCP_CONNECT_GRANT_AUDIENCE
            || claims.token_profile != MCP_CONNECT_GRANT_PROFILE
            || !canonical_uuid_v7(&claims.jti)
            || !canonical_uuid_v7(&claims.sid)
            || !canonical_uuid_v7(claims.organization_id.as_str())
            || !valid_window(claims.iat, claims.exp, now)
        {
            return Err(Rejected);
        }
        if &claims.organization_id != organization {
            return Err(WrongOrganization);
        }
        if claims.sub != person.as_str() {
            return Err(WrongPerson);
        }
        match self
            .signatures
            .verify(&signed.kid, signed.input.as_bytes(), &signed.signature)
            .await
        {
            Ok(SignatureValidity::Valid) => {}
            Ok(SignatureValidity::Invalid) => return Err(Rejected),
            Err(IssuerSignatureRefusal::Keys(_) | IssuerSignatureRefusal::Crypto { .. }) => {
                return Err(Unavailable);
            }
        }
        if self.clock.now().unix_millis().div_euclid(1000) >= claims.exp.0 {
            return Err(Rejected);
        }
        Ok(VerifiedMcpConnectGrant {
            jti: claims.jti,
            person_id: person.clone(),
            session_id: claims.sid,
            organization_id: claims.organization_id,
            workspace_id: claims.workspace_id,
            expires_at: claims.exp,
        })
    }
}

#[cfg(test)]
#[path = "mcp_connect_grant_token_test.rs"]
mod tests;
