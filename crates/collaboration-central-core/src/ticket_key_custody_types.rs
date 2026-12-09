//! Core domain types, error enums, and in-memory owner cache for Central
//! ticket signing-key lifecycle and guarded issuance (Track 1 v5 §4.4, §5).

use crate::kek_ledger::KekLedgerError;
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, KekId, StoredTicketKeyRow, TICKET_KEY_ALGORITHM,
    TICKET_KEY_PURPOSE, ValidatedUnwrappedKey,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{CorruptReason, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    ML_DSA_65_PUBLIC_KEY_BYTES, MlDsa65PublicKey, MlDsa65SigningKey, canonical_uuid_v7,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use workspace_capability_ticket::{KeyState, ValidatedTicketKeySet};
pub use workspace_capability_ticket::{
    MachineId, PersonId, WorkspaceGrant, WorkspaceId as TicketWorkspaceId, WorkspacePermissions,
};

/// Exact minimum staging interval before a staged key may be activated: 10 minutes.
pub const STAGE_INTERVAL_MS: i64 = 600_000;
/// Allowed clock skew for ticket retirement watermark checks: 30 seconds.
pub const TICKET_SKEW_MS: i64 = 30_000;
/// Minimum remaining lifetime required at Phase 3 guarded release: 60 seconds.
pub const MIN_ISSUANCE_REMAINING_MS: i64 = 60_000;

/// Stored lifecycle state of a Central ML-DSA-65 ticket signing key.
/// Decoded strictly in Rust (no SQL CHECK constraint).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TicketKeyLifecycle {
    Staged,
    Active,
    Grace,
    Retired,
    Revoked,
}

impl TicketKeyLifecycle {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Active => "active",
            Self::Grace => "grace",
            Self::Retired => "retired",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse_stored(raw: &str) -> Result<Self, StoreFailure> {
        match raw {
            "staged" => Ok(Self::Staged),
            "active" => Ok(Self::Active),
            "grace" => Ok(Self::Grace),
            "retired" => Ok(Self::Retired),
            "revoked" => Ok(Self::Revoked),
            _ => Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "lifecycle".to_owned(),
                },
            }),
        }
    }

    #[must_use]
    pub const fn to_ticket_key_state(self) -> KeyState {
        match self {
            Self::Staged => KeyState::Staged,
            Self::Active => KeyState::Active,
            Self::Grace => KeyState::Grace,
            Self::Retired => KeyState::Retired,
            Self::Revoked => KeyState::Revoked,
        }
    }
}

/// Key-lifecycle event rows written by DEL-01 into `central_revocation_log`.
/// Unknown stored `event_kind` strings are refused explicitly on decode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CentralRevocationEvent {
    TicketKeyStaged {
        kid: String,
        public_key_b64url: String,
    },
    TicketKeyActivated {
        kid: String,
    },
    TicketKeyGraced {
        kid: String,
    },
    TicketKeyRetired {
        kid: String,
    },
    TicketKeyRevoked {
        kid: String,
    },
}

impl CentralRevocationEvent {
    #[must_use]
    pub const fn event_kind(&self) -> &'static str {
        match self {
            Self::TicketKeyStaged { .. } => "ticket_key_staged",
            Self::TicketKeyActivated { .. } => "ticket_key_activated",
            Self::TicketKeyGraced { .. } => "ticket_key_graced",
            Self::TicketKeyRetired { .. } => "ticket_key_retired",
            Self::TicketKeyRevoked { .. } => "ticket_key_revoked",
        }
    }

    pub fn decode_stored(event_kind: &str, payload_json: &str) -> Result<Self, StoreFailure> {
        match event_kind {
            "ticket_key_staged"
            | "ticket_key_activated"
            | "ticket_key_graced"
            | "ticket_key_retired"
            | "ticket_key_revoked" => {}
            _ => {
                return Err(StoreFailure::Corrupt {
                    reason: CorruptReason::UnknownKind {
                        column: "event_kind".to_owned(),
                    },
                });
            }
        }
        let parsed: Self =
            serde_json::from_str(payload_json).map_err(|_| StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "payload_json".to_owned(),
                },
            })?;
        if parsed.event_kind() != event_kind {
            return Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "event_kind".to_owned(),
                },
            });
        }
        let kid = match &parsed {
            Self::TicketKeyStaged { kid, .. }
            | Self::TicketKeyActivated { kid }
            | Self::TicketKeyGraced { kid }
            | Self::TicketKeyRetired { kid }
            | Self::TicketKeyRevoked { kid } => kid,
        };
        if kid.len() != 36 || !canonical_uuid_v7(kid) {
            return Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "payload_json".to_owned(),
                },
            });
        }
        if let Self::TicketKeyStaged {
            public_key_b64url, ..
        } = &parsed
        {
            if public_key_b64url.contains('=') {
                return Err(StoreFailure::Corrupt {
                    reason: CorruptReason::BadValue {
                        column: "payload_json".to_owned(),
                    },
                });
            }
            let decoded =
                URL_SAFE_NO_PAD
                    .decode(public_key_b64url)
                    .map_err(|_| StoreFailure::Corrupt {
                        reason: CorruptReason::BadValue {
                            column: "payload_json".to_owned(),
                        },
                    })?;
            if decoded.len() != ML_DSA_65_PUBLIC_KEY_BYTES
                || URL_SAFE_NO_PAD.encode(&decoded) != *public_key_b64url
            {
                return Err(StoreFailure::Corrupt {
                    reason: CorruptReason::BadValue {
                        column: "payload_json".to_owned(),
                    },
                });
            }
        }
        Ok(parsed)
    }
}

/// One validated row from `central_revocation_log`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CentralRevocationLogEntry {
    pub id: String,
    pub seq: i64,
    pub event: CentralRevocationEvent,
    pub created_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TicketKeyCustodyError {
    #[error("ticket signing key {kid} was not found")]
    #[serde(rename_all = "camelCase")]
    KeyNotFound { kid: String },
    #[error("no active ticket signing key exists for this organization")]
    NoActiveSigningKey,
    #[error(
        "stage interval not elapsed for key {kid}: now={now_ms}, earliest_activate_at_ms={earliest_activate_at_ms}"
    )]
    #[serde(rename_all = "camelCase")]
    StageIntervalNotElapsed {
        kid: String,
        now_ms: i64,
        earliest_activate_at_ms: i64,
    },
    #[error("retire window not elapsed for key {kid}: now={now_ms}, cutoff_ms={cutoff_ms}")]
    #[serde(rename_all = "camelCase")]
    RetireWindowNotElapsed {
        kid: String,
        now_ms: i64,
        cutoff_ms: i64,
    },
    #[error("invalid lifecycle transition for key {kid} from {lifecycle:?}")]
    #[serde(rename_all = "camelCase")]
    InvalidLifecycleTransition {
        kid: String,
        lifecycle: TicketKeyLifecycle,
    },
    #[error("guarded issuance conflicted with an intervening key lifecycle change")]
    IssuanceConflict,
    #[error("guarded issuance expired: remaining ticket lifetime fell below 60 s")]
    IssuanceExpired,
    #[error("invalid ticket claims")]
    InvalidTicketClaims,
    #[error(
        "stale KEK writer: reservation generation {reservation_generation} below org floor {org_floor_generation}"
    )]
    #[serde(rename_all = "camelCase")]
    StaleKekWriter {
        reservation_generation: u32,
        org_floor_generation: u32,
    },
    #[error("KEK ledger error: {error}")]
    #[serde(rename_all = "camelCase")]
    Ledger { error: KekLedgerError },
    #[error("envelope custody failed for key {kid}: {error}")]
    #[serde(rename_all = "camelCase")]
    Custody {
        kid: String,
        error: EnvelopeCustodyError,
    },
    #[error("lifecycle transaction rolled back")]
    TransactionRolledBack,
    #[error("storage failure: {failure}")]
    #[serde(rename_all = "camelCase")]
    Store { failure: StoreFailure },
}

impl From<StoreFailure> for TicketKeyCustodyError {
    fn from(failure: StoreFailure) -> Self {
        Self::Store { failure }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OrgKekFenceError {
    #[error(
        "stale KEK writer: reservation generation {reservation_generation} is below org floor {org_floor_generation}"
    )]
    #[serde(rename_all = "camelCase")]
    StaleKekWriter {
        reservation_generation: u32,
        org_floor_generation: u32,
    },
    #[error("KEK ledger rejected reservation: {error}")]
    #[serde(rename_all = "camelCase")]
    Ledger { error: KekLedgerError },
    #[error("envelope custody check failed: {error}")]
    #[serde(rename_all = "camelCase")]
    Custody { error: EnvelopeCustodyError },
    #[error("org commit fence conflict while updating row")]
    CommitConflict,
    #[error("org store failure: {failure}")]
    #[serde(rename_all = "camelCase")]
    Store { failure: StoreFailure },
}

impl From<KekLedgerError> for OrgKekFenceError {
    fn from(error: KekLedgerError) -> Self {
        Self::Ledger { error }
    }
}

impl From<EnvelopeCustodyError> for OrgKekFenceError {
    fn from(error: EnvelopeCustodyError) -> Self {
        Self::Custody { error }
    }
}

impl From<StoreFailure> for OrgKekFenceError {
    fn from(failure: StoreFailure) -> Self {
        Self::Store { failure }
    }
}

impl From<KekLedgerError> for TicketKeyCustodyError {
    fn from(error: KekLedgerError) -> Self {
        Self::Ledger { error }
    }
}

impl From<OrgKekFenceError> for TicketKeyCustodyError {
    fn from(error: OrgKekFenceError) -> Self {
        match error {
            OrgKekFenceError::StaleKekWriter {
                reservation_generation,
                org_floor_generation,
            } => Self::StaleKekWriter {
                reservation_generation,
                org_floor_generation,
            },
            OrgKekFenceError::Ledger { error } => Self::Ledger { error },
            OrgKekFenceError::Custody { error } => Self::Custody {
                kid: String::new(),
                error,
            },
            OrgKekFenceError::CommitConflict => Self::TransactionRolledBack,
            OrgKekFenceError::Store { failure } => Self::Store { failure },
        }
    }
}

struct CachedOwnerKey<K: MlDsa65SigningKey> {
    organization_id: String,
    key_purpose: String,
    algorithm: String,
    kek_id: KekId,
    stored_wrapped_seed: Vec<u8>,
    stored_public_key: Vec<u8>,
    derived_public_key: Box<MlDsa65PublicKey>,
    signing_key: Arc<K>,
}

struct TicketKeyOwnerCacheState<K: MlDsa65SigningKey> {
    entries: BTreeMap<String, CachedOwnerKey<K>>,
    eviction_epoch: u64,
}

/// Per-owner in-memory cache populated ONLY from §4.3 unwrap-and-derive (§4.4)
/// and evicted immediately on `retire` or `revoke` (F10, F2).
pub struct TicketKeyOwnerCache<K: MlDsa65SigningKey> {
    state: Mutex<TicketKeyOwnerCacheState<K>>,
}

impl<K: MlDsa65SigningKey> Default for TicketKeyOwnerCache<K> {
    fn default() -> Self {
        Self {
            state: Mutex::new(TicketKeyOwnerCacheState {
                entries: BTreeMap::new(),
                eviction_epoch: 0,
            }),
        }
    }
}

impl<K: MlDsa65SigningKey> TicketKeyOwnerCache<K> {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn snapshot_epoch(&self) -> u64 {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.eviction_epoch
    }

    pub fn insert_validated(
        &self,
        observed_epoch: u64,
        row: &StoredTicketKeyRow<'_>,
        kek_id: KekId,
        validated: ValidatedUnwrappedKey<K>,
    ) -> Arc<K> {
        let kid = validated.kid().to_owned();
        let derived_public_key = Box::new(*validated.derived_public_key());
        let signing_key = Arc::new(validated.into_signing_key());
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.eviction_epoch == observed_epoch {
            guard.entries.insert(
                kid,
                CachedOwnerKey {
                    organization_id: row.organization_id.to_owned(),
                    key_purpose: row.key_purpose.to_owned(),
                    algorithm: row.algorithm.to_owned(),
                    kek_id,
                    stored_wrapped_seed: row.wrapped_seed.to_vec(),
                    stored_public_key: row.public_key.to_vec(),
                    derived_public_key,
                    signing_key: signing_key.clone(),
                },
            );
        }
        signing_key
    }

    pub fn evict(&self, kid: &str) -> bool {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.eviction_epoch = guard.eviction_epoch.saturating_add(1);
        guard.entries.remove(kid).is_some()
    }

    #[must_use]
    pub fn contains_kid(&self, kid: &str) -> bool {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entries.contains_key(kid)
    }

    #[must_use]
    pub fn cached_public_key(&self, kid: &str) -> Option<Box<MlDsa65PublicKey>> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entries
            .get(kid)
            .map(|entry| entry.derived_public_key.clone())
    }

    pub(crate) fn get_verified(
        &self,
        expected_org: &OrganizationId,
        keks: &KekDocument,
        row: &StoredTicketKeyRow<'_>,
    ) -> Option<(Arc<K>, Box<MlDsa65PublicKey>)> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let matches = row.organization_id == expected_org.as_str()
            && row.key_purpose == TICKET_KEY_PURPOSE
            && row.algorithm == TICKET_KEY_ALGORITHM
            && guard.entries.get(row.kid).is_some_and(|entry| {
                entry.organization_id == row.organization_id
                    && entry.key_purpose == row.key_purpose
                    && entry.algorithm == row.algorithm
                    && entry.kek_id.as_str() == row.kek_id
                    && keks.get(&entry.kek_id).is_some()
                    && entry.stored_wrapped_seed == row.wrapped_seed
                    && entry.stored_public_key == row.public_key
            });
        if matches {
            let entry = guard.entries.get(row.kid)?;
            Some((entry.signing_key.clone(), entry.derived_public_key.clone()))
        } else {
            guard.entries.remove(row.kid);
            None
        }
    }
}

/// Receipt from staging a new ticket signing key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedKeyReceipt {
    pub kid: String,
    pub kek_id: KekId,
    pub derived_public_key: Box<MlDsa65PublicKey>,
    pub log_seq: i64,
}

/// Receipt from activating, gracing, retiring, or revoking a key.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyLifecycleTransitionReceipt {
    pub kid: String,
    pub lifecycle: TicketKeyLifecycle,
    pub lifecycle_generation: i64,
    pub graced_previous_kid: Option<String>,
    pub log_seq: i64,
}

/// Inputs for issuing a workspace-capability ticket through the 3-phase primitive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TicketIssuanceClaims {
    pub person_id: PersonId,
    pub machine_id: MachineId,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub grants: Vec<WorkspaceGrant>,
}

/// Ticket returned ONLY after Phase 3 guarded release commits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IssuedTicket {
    pub token: String,
    pub kid: String,
    pub lifecycle_at_release: TicketKeyLifecycle,
    pub derived_public_key: Box<MlDsa65PublicKey>,
}

/// Result of one atomic key-set snapshot read (Track 1 §4.4, §5, F8).
#[derive(Clone, Debug)]
pub struct ValidatedKeySetSnapshot {
    pub cut_seq: i64,
    pub key_set: ValidatedTicketKeySet,
    pub derived_keys: Vec<(String, TicketKeyLifecycle, Box<MlDsa65PublicKey>)>,
}
