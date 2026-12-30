use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};
pub use workspace_ids::PersonId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected an RFC UUIDv7")]
pub struct InvalidUuidV7;

macro_rules! account_ids {
    ($($name:ident),+) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(Uuid);

        impl $name {
            /// The caller supplies its clock sample and ten fresh random bytes, never token data.
            #[must_use]
            pub fn new_v7(unix_ms: u64, entropy: [u8; 10]) -> Self {
                Self(uuid::Builder::from_unix_timestamp_millis(unix_ms, &entropy).into_uuid())
            }

            pub fn from_uuid(id: Uuid) -> Result<Self, InvalidUuidV7> {
                if id.get_version_num() != 7 || id.get_variant() != Variant::RFC4122 {
                    return Err(InvalidUuidV7);
                }
                Ok(Self(id))
            }

            pub fn as_uuid(self) -> Uuid { self.0 }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidUuidV7;
            fn try_from(raw: String) -> Result<Self, Self::Error> {
                let id = Uuid::parse_str(&raw).map_err(|_| InvalidUuidV7)?;
                if id.hyphenated().to_string() != raw { return Err(InvalidUuidV7); }
                Self::from_uuid(id)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String { id.0.to_string() }
        }
    )+};
}

account_ids!(
    AccountProfileId,
    CeremonyId,
    PrincipalSlotId,
    AccountRouterHookEventId,
    ExhaustionEpisodeId,
    ReservationId,
    ProjectionId,
    ObservationId
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DoorEpoch(u64);

impl DoorEpoch {
    pub const MAX: Self = Self(u64::MAX);
    pub const fn initial() -> Self {
        Self(0)
    }
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ProfileLabel(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("profile label must contain 1 to 128 characters without control characters")]
pub struct InvalidProfileLabel;

impl TryFrom<String> for ProfileLabel {
    type Error = InvalidProfileLabel;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let label = raw.trim();
        if label.is_empty() || label.chars().count() > 128 || raw.chars().any(char::is_control) {
            return Err(InvalidProfileLabel);
        }
        Ok(Self(label.to_owned()))
    }
}

impl ProfileLabel {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AccountHarnessKind {
    Codex,
    Claude,
    Antigravity,
    GrokBuild,
    Cursor,
}

impl AccountHarnessKind {
    /// The name a person reads.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::GrokBuild => "Grok",
            Self::Cursor => "Cursor",
        }
    }

    pub const fn canonical_endpoint_id(self) -> &'static str {
        match self {
            Self::Codex => "codex-local",
            Self::Claude => "claude-local",
            Self::Antigravity => "antigravity-local",
            Self::GrokBuild => "grok-local",
            Self::Cursor => "cursor-local",
        }
    }

    /// The harness whose sessions a Router endpoint holds, by its canonical id.
    pub fn from_canonical_endpoint_id(endpoint_id: &str) -> Option<Self> {
        [
            Self::Codex,
            Self::Claude,
            Self::Antigravity,
            Self::GrokBuild,
            Self::Cursor,
        ]
        .into_iter()
        .find(|kind| kind.canonical_endpoint_id() == endpoint_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessAuthMethod {
    #[serde(rename = "oauth")]
    OAuth,
    SetupToken,
    ApiKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileAdminStatus {
    Enabled,
    Disabled,
    Draining,
    Retired,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditUsagePolicy {
    Allow,
    #[default]
    Disallow,
}

pub const MAX_WEEKLY_QUOTA_FLOOR_BPS: u16 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16")]
pub struct WeeklyQuotaFloorBps(u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("weekly quota floor exceeds 10000 basis points")]
pub struct InvalidWeeklyQuotaFloor;

impl TryFrom<u16> for WeeklyQuotaFloorBps {
    type Error = InvalidWeeklyQuotaFloor;
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        (value <= MAX_WEEKLY_QUOTA_FLOOR_BPS)
            .then_some(Self(value))
            .ok_or(InvalidWeeklyQuotaFloor)
    }
}

impl WeeklyQuotaFloorBps {
    pub const fn as_bps(self) -> u16 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountProfile {
    pub profile_id: AccountProfileId,
    pub label: ProfileLabel,
    pub harness: AccountHarnessKind,
    pub owner_person_id: PersonId,
    pub auth_method: HarnessAuthMethod,
    pub local_principal_digest: Option<crate::LocalPrincipalDigest>,
    pub admin_status: ProfileAdminStatus,
    pub credit_usage_policy: CreditUsagePolicy,
    pub weekly_quota_floor_bps: Option<WeeklyQuotaFloorBps>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub principal_slot_id: Option<PrincipalSlotId>,
}

#[cfg(test)]
#[path = "profile_test.rs"]
mod tests;
