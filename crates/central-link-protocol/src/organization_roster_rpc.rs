//! Central's private read-only organization roster contract.
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Serialize};

pub const ORGANIZATION_ROSTER_ROUTE: &str = "/internal/organization-roster";
pub const ORGANIZATION_ROSTER_MAX_PAGE_LIMIT: u8 = 25;
pub const ORGANIZATION_ROSTER_CURSOR_MAX_BYTES: usize = 512;
pub const ORGANIZATION_ROSTER_CURSOR_PREFIX: &str = "v1.";
pub const MAX_ORGANIZATION_ROSTER_BODY_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid organization roster cursor")]
pub struct OrganizationRosterCursorError;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OrganizationRosterCursor(String);

impl TryFrom<String> for OrganizationRosterCursor {
    type Error = OrganizationRosterCursorError;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        if !(1..=ORGANIZATION_ROSTER_CURSOR_MAX_BYTES).contains(&raw.len())
            || !raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b))
        {
            return Err(OrganizationRosterCursorError);
        }
        Ok(Self(raw))
    }
}

impl From<OrganizationRosterCursor> for String {
    fn from(cursor: OrganizationRosterCursor) -> Self {
        cursor.0
    }
}

impl OrganizationRosterCursor {
    #[must_use]
    pub fn for_organization(id: &OrganizationId) -> Self {
        Self(format!(
            "{ORGANIZATION_ROSTER_CURSOR_PREFIX}{}",
            id.as_str()
        ))
    }
    pub fn parse_v1_organization_id(
        &self,
    ) -> Result<OrganizationId, OrganizationRosterCursorError> {
        let suffix = self
            .0
            .strip_prefix(ORGANIZATION_ROSTER_CURSOR_PREFIX)
            .ok_or(OrganizationRosterCursorError)?;
        OrganizationId::try_from(suffix.to_owned()).map_err(|_| OrganizationRosterCursorError)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OrganizationRosterPageLimit(u8);

impl TryFrom<u8> for OrganizationRosterPageLimit {
    type Error = &'static str;
    fn try_from(limit: u8) -> Result<Self, Self::Error> {
        if (1..=ORGANIZATION_ROSTER_MAX_PAGE_LIMIT).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err("organization roster limit must be between 1 and 25")
        }
    }
}
impl From<OrganizationRosterPageLimit> for u8 {
    fn from(limit: OrganizationRosterPageLimit) -> Self {
        limit.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OrganizationRosterRequest {
    OrganizationExists {
        organization_id: OrganizationId,
    },
    ListOrganizationIdsPage {
        // A null cursor begins a walk. An omitted cursor is a malformed request.
        #[serde(deserialize_with = "Option::deserialize")]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<String>))]
        cursor: Option<OrganizationRosterCursor>,
        limit: OrganizationRosterPageLimit,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OrganizationRosterReply {
    OrganizationExists {
        organization_id: OrganizationId,
        exists: bool,
    },
    OrganizationIdsPage {
        organization_ids: Vec<OrganizationId>,
        #[serde(deserialize_with = "Option::deserialize")]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<String>))]
        next_cursor: Option<OrganizationRosterCursor>,
    },
}

#[cfg(test)]
#[path = "organization_roster_rpc_test.rs"]
mod tests;
#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
#[path = "organization_roster_rpc_typescript_test.rs"]
mod typescript_tests;
