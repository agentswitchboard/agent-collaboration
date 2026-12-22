//! Stage 1 caller proof for the private MCP portal. Live standing belongs to Central.
use crate::IssuerSignatureVerifier;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_identity_protocol::{OrganizationId, UnixSeconds};
use fleet_runtime_ports::{
    Clock, IssuerKeySource, MlDsa65Verification, SignatureValidity, canonical_uuid_v7,
};
use serde::{Deserialize, Deserializer};
use std::sync::Arc;
use workspace_ids::{
    CentralSessionId, MachineId, PersonId, RouterRunId, WorkspaceBotId, WorkspaceId,
};

pub const MCP_PORTAL_TOKEN_AUDIENCE: &str = "switchboard-mcp-portal";
pub const MCP_PORTAL_TOKEN_PROFILE: &str = "mcp-portal-caller";
pub const MCP_PORTAL_TOKEN_TYPE: &str = "at+jwt";
pub const MCP_PORTAL_TOKEN_MAX_LIFETIME_SECONDS: i64 = 300;
pub const MCP_PORTAL_TOKEN_ISSUED_AT_SKEW_SECONDS: i64 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum McpPortalTokenRefusal {
    #[error("portal token rejected")]
    Rejected,
    #[error("portal token belongs to another organization")]
    WrongOrganization,
    #[error("portal token belongs to another workspace")]
    WrongWorkspace,
    #[error("portal trust is not configured")]
    Unconfigured,
    #[error("portal token verification unavailable")]
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpPortalCallerClaim {
    Person {
        person_id: PersonId,
    },
    MachineSession {
        central_session_id: CentralSessionId,
        machine_id: MachineId,
        #[serde(default, deserialize_with = "present_run_id")]
        router_run_id: Option<RouterRunId>,
    },
    WorkspaceBot {
        bot_id: WorkspaceBotId,
    },
}

// Omission is allowed, an explicit JSON null is not.
fn present_run_id<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<RouterRunId>, D::Error> {
    RouterRunId::deserialize(decoder).map(Some)
}

impl McpPortalCallerClaim {
    #[must_use]
    pub fn subject(&self) -> String {
        match self {
            Self::Person { person_id } => format!("person:{person_id}"),
            Self::MachineSession {
                central_session_id, ..
            } => format!("machine_session:{central_session_id}"),
            Self::WorkspaceBot { bot_id } => format!("workspace_bot:{bot_id}"),
        }
    }
}

/// Only successful verification constructs this proof for the addressed workspace.
#[derive(Debug, Eq, PartialEq)]
pub struct VerifiedMcpPortalToken {
    workspace_id: WorkspaceId,
    caller: McpPortalCallerClaim,
    expires_at: UnixSeconds,
}

impl VerifiedMcpPortalToken {
    #[must_use]
    pub fn workspace_id(&self) -> &WorkspaceId {
        &self.workspace_id
    }
    #[must_use]
    pub fn expires_at(&self) -> UnixSeconds {
        self.expires_at
    }
    #[must_use]
    pub fn into_caller(self) -> McpPortalCallerClaim {
        self.caller
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortalHeader {
    alg: String,
    typ: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortalClaims {
    iss: String,
    aud: String,
    sub: String,
    iat: UnixSeconds,
    exp: UnixSeconds,
    jti: String,
    token_profile: String,
    organization_id: OrganizationId,
    workspace_id: WorkspaceId,
    caller: McpPortalCallerClaim,
}

fn valid_window(iat: UnixSeconds, exp: UnixSeconds, now: i64) -> bool {
    exp > iat
        && exp.0 - iat.0 <= MCP_PORTAL_TOKEN_MAX_LIFETIME_SECONDS
        && iat.0 <= now + MCP_PORTAL_TOKEN_ISSUED_AT_SKEW_SECONDS
        && now < exp.0
}

fn decode_segment(segment: &str) -> Result<Vec<u8>, McpPortalTokenRefusal> {
    let bytes = URL_SAFE_NO_PAD
        .decode(segment)
        .map_err(|_| McpPortalTokenRefusal::Rejected)?;
    if bytes.is_empty() || URL_SAFE_NO_PAD.encode(&bytes) != segment {
        return Err(McpPortalTokenRefusal::Rejected);
    }
    Ok(bytes)
}

pub struct McpPortalTokenVerifier<Ml, Keys> {
    signatures: IssuerSignatureVerifier<Ml, Keys>,
    clock: Arc<dyn Clock>,
    issuer: String,
}

impl<Ml: MlDsa65Verification, Keys: IssuerKeySource> McpPortalTokenVerifier<Ml, Keys> {
    #[must_use]
    pub fn new(
        signatures: IssuerSignatureVerifier<Ml, Keys>,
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
        workspace: &WorkspaceId,
    ) -> Result<VerifiedMcpPortalToken, McpPortalTokenRefusal> {
        use McpPortalTokenRefusal::{Rejected, Unavailable, WrongOrganization, WrongWorkspace};
        if self.issuer.is_empty() {
            return Err(McpPortalTokenRefusal::Unconfigured);
        }
        if token.len() > 16_384 || token.starts_with("pcv1.") {
            return Err(Rejected);
        }
        let (input, signature) = token.rsplit_once('.').ok_or(Rejected)?;
        let (header, payload) = input.split_once('.').ok_or(Rejected)?;
        let signature = decode_segment(signature)?;
        let header: PortalHeader =
            serde_json::from_slice(&decode_segment(header)?).map_err(|_| Rejected)?;
        if signature.len() != fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES
            || header.alg != "ML-DSA-65"
            || header.typ != MCP_PORTAL_TOKEN_TYPE
            || !canonical_uuid_v7(&header.kid)
        {
            return Err(Rejected);
        }
        // Untrusted fields may reject a request early. They never select a key source.
        let claims: PortalClaims =
            serde_json::from_slice(&decode_segment(payload)?).map_err(|_| Rejected)?;
        let now = self.clock.now().unix_millis().div_euclid(1000);
        if claims.iss != self.issuer
            || url::Url::parse(&claims.iss).is_err()
            || claims.aud != MCP_PORTAL_TOKEN_AUDIENCE
            || claims.token_profile != MCP_PORTAL_TOKEN_PROFILE
            || claims.sub != claims.caller.subject()
            || !canonical_uuid_v7(&claims.jti)
            || !canonical_uuid_v7(claims.organization_id.as_str())
            || !valid_window(claims.iat, claims.exp, now)
        {
            return Err(Rejected);
        }
        if &claims.organization_id != organization {
            return Err(WrongOrganization);
        }
        if &claims.workspace_id != workspace {
            return Err(WrongWorkspace);
        }
        match self
            .signatures
            .verify(&header.kid, input.as_bytes(), &signature)
            .await
        {
            Ok(SignatureValidity::Valid) => {}
            Ok(SignatureValidity::Invalid) => return Err(Rejected),
            Err(
                fleet_contracts::IssuerSignatureRefusal::Keys(
                    fleet_contracts::IssuerKeysUnavailable::RegressiveKeySetOrder
                    | fleet_contracts::IssuerKeysUnavailable::ConflictingKeySetAtSameOrder
                    | fleet_contracts::IssuerKeysUnavailable::MalformedKeySet
                    | fleet_contracts::IssuerKeysUnavailable::CacheUnavailable
                    | fleet_contracts::IssuerKeysUnavailable::RefreshThrottled
                    | fleet_contracts::IssuerKeysUnavailable::InvalidClock
                    | fleet_contracts::IssuerKeysUnavailable::Fetch { .. },
                )
                | fleet_contracts::IssuerSignatureRefusal::Crypto { .. },
            ) => return Err(Unavailable),
        }
        if self.clock.now().unix_millis().div_euclid(1000) >= claims.exp.0 {
            return Err(Rejected);
        }
        Ok(VerifiedMcpPortalToken {
            workspace_id: claims.workspace_id,
            caller: claims.caller,
            expires_at: claims.exp,
        })
    }
}

#[cfg(test)]
#[path = "mcp_portal_token_test.rs"]
mod tests;
