//! JSON inside a person's signed access token.
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
use crate::FenceRevision;
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
use fleet_identity_protocol::{UnixMillis, UnixSeconds};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(serde::Serialize)
)]
pub struct PersonTokenHeader {
    pub(super) alg: String,
    pub(super) kid: String,
    pub(super) typ: Option<String>,
}

/// RFC 7519 allows one audience string or an array of them.
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
#[derive(Deserialize, serde::Serialize, specta::Type)]
#[serde(untagged)]
pub(super) enum PersonTokenAudience {
    One(String),
    Many(Vec<String>),
}

#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
#[derive(Deserialize, serde::Serialize, specta::Type)]
pub(super) struct PersonTokenConfirmation {
    pub(super) jkt: String,
}

#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
#[derive(Deserialize, serde::Serialize, specta::Type)]
pub struct PersonClaims {
    pub(super) iss: String,
    pub(super) aud: PersonTokenAudience,
    pub(super) sub: String,
    pub(super) sid: String,
    pub(super) iat: UnixSeconds,
    pub(super) exp: UnixSeconds,
    pub(super) cnf: PersonTokenConfirmation,
    pub(super) token_profile: String,
    pub(super) organization_id: String,
    pub(super) authorization_subject_id: String,
    pub(super) person_revision: FenceRevision,
    pub(super) organization_revision: FenceRevision,
    pub(super) permission_policy_digest: String,
    #[specta(type = Vec<crate::FleetPermission>)]
    pub(super) permissions: Vec<String>,
    pub(super) second_factor_at: Option<UnixSeconds>,
    #[serde(default)]
    pub(super) second_factor_method: Option<String>,
    pub(super) session_expires_at_ms: UnixMillis,
    pub(super) authorization_snapshot_at_ms: UnixMillis,
    pub(super) authorization_snapshot_valid_until_ms: UnixMillis,
}
