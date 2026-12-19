//! Organization owner operations expose signing metadata only.
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use workspace_ids::RequestId;
pub use workspace_ids::TicketSigningKeyId;

pub struct OrganizationTicketSigningKeysRpc;
impl IndependentReplyRpc for OrganizationTicketSigningKeysRpc {}
impl Rpc for OrganizationTicketSigningKeysRpc {
    type Target = OrganizationId;
    type Request = OrganizationTicketSigningKeysRequest;
    type Reply = Box<OrganizationTicketSigningKeysReply>;
}

person_wire_union! {
    tag = "operation";
    pub enum OrganizationTicketSigningKeysRequest {
        List {},
        Stage { operation_id: RequestId },
        Activate { operation_id: RequestId, kid: TicketSigningKeyId },
        Retire { operation_id: RequestId, kid: TicketSigningKeyId },
        Revoke { operation_id: RequestId, kid: TicketSigningKeyId },
    }
}

person_wire_union! {
    tag = "result";
    pub enum OrganizationTicketSigningKeysReply {
        Listed { now_ms: UnixMillis, stage_interval_ms: u32, retire_skew_ms: u32, keys: Vec<TicketSigningKeySummary> },
        Staged { key: TicketSigningKeySummary },
        Activated { key: TicketSigningKeySummary, graced_previous_kid: Option<TicketSigningKeyId> => "Option::deserialize" },
        Retired { key: TicketSigningKeySummary },
        Revoked { key: TicketSigningKeySummary },
        Refused { reason: OrganizationTicketSigningKeysRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    pub enum OrganizationTicketSigningKeysRefusal {
        NotPermitted {},
        FreshPasskeyRequired { within_seconds: u32 },
        OperationConflict {},
        StagedKeyAlreadyExists { kid: TicketSigningKeyId },
        KeyNotFound { kid: TicketSigningKeyId },
        StageIntervalNotElapsed { kid: TicketSigningKeyId, earliest_activate_at_ms: UnixMillis },
        RetireWindowNotElapsed { kid: TicketSigningKeyId, earliest_retire_at_ms: UnixMillis },
        InvalidTransition { kid: TicketSigningKeyId, current_lifecycle: TicketSigningKeyLifecycleWire },
        KeyCustodyUnavailable { reason: KeyCustodyUnavailableReason },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum KeyCustodyUnavailableReason {
    KekUnavailable,
    StaleKekWriter,
    LedgerUnavailable,
    CryptoFailure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum TicketSigningKeyLifecycleWire {
    Staged,
    Active,
    Grace,
    Retired,
    Revoked,
}

person_wire_record! {
    pub struct TicketSigningKeySummary {
        pub kid: TicketSigningKeyId,
        pub algorithm: String,
        pub lifecycle: TicketSigningKeyLifecycleWire,
        pub lifecycle_generation: i64,
        pub staged_at_ms: UnixMillis,
        pub earliest_activate_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub activated_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub graced_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub last_issued_expires_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub earliest_retire_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub retired_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub revoked_at_ms: Option<UnixMillis> => "Option::deserialize",
    }
}

#[cfg(test)]
#[path = "ticket_signing_keys_test.rs"]
mod tests;
