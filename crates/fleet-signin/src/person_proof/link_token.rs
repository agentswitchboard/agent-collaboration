//! The short bearer Sign-in mints for one person's direct WebSocket to Central.
//!
//! Every claim that needs no key is checked before the signature, so a token
//! that could never be admitted never causes an issuer key fetch.

use super::{
    SecondFactorMethod,
    compact_jwt::{CompactJwt, MAX_SAFE_INTEGER, from_json, uuid_v7},
    refusal::PersonRequestRefusal,
    verifier::{PersonHeaderPolicy, PersonLifetime, PersonProofVerifier, validate_person_lifetime},
};
use crate::{FenceRevision, FleetPermission};
use fleet_identity_protocol::{OrganizationId, UnixMillis, UnixSeconds};
use fleet_runtime_ports::{Ed25519Verification, Es256Verification, IssuerKeySource};
use serde::Deserialize;
use uuid::Uuid;
use workspace_ids::{MachineId, PersonId};

const MAX_UPGRADE_LIFETIME_SECONDS: i64 = 60;
/// A token issued up to this far in Central's future is still accepted.
const ISSUED_AT_SKEW_SECONDS: i64 = 5;
const ED25519_SIGNATURE_BYTES: usize = 64;

/// The client surface a person's link was minted for. The CLI and gateway share a route and audience.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PersonClientType {
    /// The Sign-in web app's browser islands, on `/ws/web`.
    Web,
    /// The owner's command-line client, on `/ws/cli`.
    Cli,
    /// Machine-pinned gateway on the CLI route.
    TuiGateway,
}

impl PersonClientType {
    pub(super) const fn max_snapshot_lifetime_ms(self) -> i64 {
        match self {
            Self::Web => 3_600_000,
            Self::Cli | Self::TuiGateway => 300_000,
        }
    }

    /// The `token_profile` claim Sign-in writes for this surface.
    #[must_use]
    pub const fn token_profile(self) -> &'static str {
        match self {
            Self::Web => "person-ws-web",
            Self::Cli => "person-ws-cli",
            Self::TuiGateway => "person-ws-tui-gateway",
        }
    }

    /// The approval policy for sockets of this client type. Owner decisions
    /// approvals/D1 and D5: approvals may come from any client, so all answer
    /// `true`; a future client type must decide here explicitly.
    #[must_use]
    pub const fn allows_approval(self) -> bool {
        match self {
            Self::Web | Self::Cli | Self::TuiGateway => true,
        }
    }
}

/// The claims of a person link bearer. `aud` is one string; an array is refused.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type, serde::Serialize)
)]
pub struct PersonLinkClaims {
    pub(super) iss: String,
    pub(super) aud: String,
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        specta(type = String)
    )]
    pub(super) sub: PersonId,
    /// The person's Sign-in session, a UUIDv7.
    pub(super) sid: String,
    pub(super) iat: UnixSeconds,
    pub(super) exp: UnixSeconds,
    /// This bearer's single-use identity, a UUIDv7.
    pub(super) jti: String,
    pub(super) token_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target_machine_id: Option<MachineId>,
    pub(super) organization_id: OrganizationId,
    pub(super) authorization_subject_id: String,
    pub(super) person_revision: FenceRevision,
    pub(super) organization_revision: FenceRevision,
    pub(super) permission_policy_digest: String,
    pub(super) permissions: Vec<FleetPermission>,
    pub(super) session_expires_at_ms: UnixMillis,
    pub(super) authorization_snapshot_at_ms: UnixMillis,
    pub(super) authorization_snapshot_valid_until_ms: UnixMillis,
    pub(super) second_factor_at: Option<UnixSeconds>,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<String>))]
    pub(super) second_factor_method: Option<SecondFactorMethod>,
}

/// What a host expects of a bearer presented on one client route.
#[derive(Clone, Copy, Debug)]
pub struct PersonLinkExpectation<'a> {
    pub client_type: PersonClientType,
    /// The deployment's configured audience for `client_type`.
    pub audience: &'a str,
    /// The organization named by the route's URL.
    pub organization: &'a OrganizationId,
}

/// A bearer's single-use identity: its `jti`, always a UUIDv7.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PersonLinkTokenId(Uuid);

impl PersonLinkTokenId {
    #[must_use]
    pub const fn uuid(self) -> Uuid {
        self.0
    }
}

impl TryFrom<&str> for PersonLinkTokenId {
    type Error = PersonRequestRefusal;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        uuid_v7(value, PersonRequestRefusal::PersonClaims).map(Self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonLinkSecondFactor {
    pub at: UnixSeconds,
    pub method: SecondFactorMethod,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonLinkFacts {
    pub target_machine_id: Option<MachineId>,
    pub client_type: PersonClientType,
    pub organization_id: OrganizationId,
    pub person_id: PersonId,
    pub session_id: Uuid,
    pub authorization_subject_id: String,
    pub person_revision: FenceRevision,
    pub organization_revision: FenceRevision,
    pub permission_policy_digest: String,
    pub permissions: Vec<FleetPermission>,
    pub second_factor: Option<PersonLinkSecondFactor>,
    pub authorization_snapshot_at_ms: UnixMillis,
    pub authorization_snapshot_valid_until_ms: UnixMillis,
    pub session_expires_at_ms: UnixMillis,
}

/// Successful signature and upgrade-time claims checks. Live floors and the
/// single-use record still apply.
#[derive(Clone, Debug)]
pub struct CheckedPersonLink {
    facts: PersonLinkFacts,
    token_id: PersonLinkTokenId,
    /// The bearer's own `exp`, in milliseconds: from then on no copy verifies.
    token_expires_at_ms: i64,
    upgrade_expires_at_ms: i64,
}

impl CheckedPersonLink {
    pub fn upgrade_expires_at_ms(&self) -> i64 {
        self.upgrade_expires_at_ms
    }

    pub fn token_expires_at_ms(&self) -> i64 {
        self.token_expires_at_ms
    }

    pub fn token_id(&self) -> PersonLinkTokenId {
        self.token_id
    }

    pub fn facts(&self) -> &PersonLinkFacts {
        &self.facts
    }
}

impl<Ed: Ed25519Verification, Es: Es256Verification, Keys: IssuerKeySource>
    PersonProofVerifier<Ed, Es, Keys>
{
    pub async fn verify_person_link(
        &self,
        token: &str,
        expected: PersonLinkExpectation<'_>,
    ) -> Result<CheckedPersonLink, PersonRequestRefusal> {
        if expected.audience.is_empty() || self.trusted_issuer().is_empty() {
            return Err(PersonRequestRefusal::Policy);
        }
        let parsed = CompactJwt::parse(token)?;
        let key_id = self.signed_token_key(&parsed, PersonHeaderPolicy::Link)?;
        if parsed.signature.len() != ED25519_SIGNATURE_BYTES {
            return Err(PersonRequestRefusal::TokenSignature);
        }
        let claims: PersonLinkClaims =
            from_json(&parsed.claims, PersonRequestRefusal::PersonClaims)?;
        let checked = self.check_link_claims(claims, expected)?;
        self.check_token_signature(&key_id, &parsed).await?;
        Ok(checked)
    }

    fn check_link_claims(
        &self,
        claims: PersonLinkClaims,
        expected: PersonLinkExpectation<'_>,
    ) -> Result<CheckedPersonLink, PersonRequestRefusal> {
        if claims.iss != self.trusted_issuer() {
            return Err(PersonRequestRefusal::Issuer);
        }
        if claims.aud != expected.audience {
            return Err(PersonRequestRefusal::Audience);
        }
        let client_type = match expected.client_type {
            PersonClientType::Cli
                if claims.token_profile == PersonClientType::TuiGateway.token_profile() =>
            {
                PersonClientType::TuiGateway
            }
            client if claims.token_profile == client.token_profile() => client,
            _ => return Err(PersonRequestRefusal::Profile),
        };
        if (client_type == PersonClientType::TuiGateway) != claims.target_machine_id.is_some() {
            return Err(PersonRequestRefusal::PersonClaims);
        }
        if &claims.organization_id != expected.organization {
            return Err(PersonRequestRefusal::OrganizationMismatch);
        }
        let now_ms = self.clock_millis();
        if claims.iat.0 > now_ms.div_euclid(1000) + ISSUED_AT_SKEW_SECONDS
            || claims
                .exp
                .0
                .checked_sub(claims.iat.0)
                .is_none_or(|lifetime| !(1..=MAX_UPGRADE_LIFETIME_SECONDS).contains(&lifetime))
            || claims.permission_policy_digest.is_empty()
        {
            return Err(PersonRequestRefusal::PersonClaims);
        }
        let token_id = PersonLinkTokenId::try_from(claims.jti.as_str())?;
        let session_id = uuid_v7(&claims.sid, PersonRequestRefusal::PersonClaims)?;
        uuid_v7(
            &claims.authorization_subject_id,
            PersonRequestRefusal::PersonClaims,
        )?;
        let second_factor = match (claims.second_factor_at, claims.second_factor_method) {
            (None, None) => None,
            (Some(at), Some(method)) if at.0 <= MAX_SAFE_INTEGER / 1000 && !method.is_empty() => {
                Some(PersonLinkSecondFactor { at, method })
            }
            (None, Some(_)) | (Some(_), None) | (Some(_), Some(_)) => {
                return Err(PersonRequestRefusal::PersonClaims);
            }
        };
        let upgrade_expires_at_ms = validate_person_lifetime(
            PersonLifetime {
                expires_seconds: claims.exp.0,
                snapshot_ms: claims.authorization_snapshot_at_ms.0,
                snapshot_expires_ms: claims.authorization_snapshot_valid_until_ms.0,
                session_expires_ms: claims.session_expires_at_ms.0,
            },
            now_ms,
            ISSUED_AT_SKEW_SECONDS * 1000,
            client_type.max_snapshot_lifetime_ms(),
        )?;
        let token_expires_at_ms = claims
            .exp
            .0
            .checked_mul(1000)
            .ok_or(PersonRequestRefusal::ExpiryBounds)?;
        Ok(CheckedPersonLink {
            token_id,
            token_expires_at_ms,
            upgrade_expires_at_ms,
            facts: PersonLinkFacts {
                client_type,
                target_machine_id: claims.target_machine_id,
                organization_id: claims.organization_id,
                person_id: claims.sub,
                session_id,
                authorization_subject_id: claims.authorization_subject_id,
                person_revision: claims.person_revision,
                organization_revision: claims.organization_revision,
                permission_policy_digest: claims.permission_policy_digest,
                permissions: claims.permissions,
                second_factor,
                authorization_snapshot_at_ms: claims.authorization_snapshot_at_ms,
                authorization_snapshot_valid_until_ms: claims.authorization_snapshot_valid_until_ms,
                session_expires_at_ms: claims.session_expires_at_ms,
            },
        })
    }
}

#[cfg(test)]
#[path = "link_token_test.rs"]
mod tests;
