//! Metadata retained for a provider operation.

use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderPromptStopReason, ProviderReconciliationState, SessionRef,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderOperationRecord {
    pub antigravity_account_id: Option<uuid::Uuid>,
    pub operation_id: OperationId,
    pub operation_kind: ProviderOperationKind,
    pub binding: ConversationBindingIdentity,
    pub target: Option<SessionRef>,
    pub stage: ProviderOperationStage,
    pub effect: ProviderOperationEffect,
    pub reconciliation_state: ProviderReconciliationState,
    pub admitted_at_ms: i64,
    pub dispatched_at_ms: Option<i64>,
    pub terminal_at_ms: Option<i64>,
    pub terminal_stop_reason: Option<ProviderPromptStopReason>,
    pub updated_at_ms: i64,
}

pub fn decode_pin(value: Option<String>) -> Result<Option<uuid::Uuid>, crate::SessionStoreError> {
    value
        .map(|raw| {
            uuid::Uuid::parse_str(&raw)
                .ok()
                .filter(|id| id.to_string() == raw && valid_pin(*id))
                .ok_or(crate::SessionStoreError::InvalidRecord)
        })
        .transpose()
}

pub fn valid_pin(id: uuid::Uuid) -> bool {
    id.get_variant() == uuid::Variant::RFC4122 && id.get_version_num() == 7
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderOperationAdmission {
    pub operation_id: OperationId,
    pub operation_kind: ProviderOperationKind,
    pub binding: ConversationBindingIdentity,
    pub admitted_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderOperationAdmissionResult {
    Admitted(ProviderOperationRecord),
    Existing(ProviderOperationRecord),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredUncertainOperation {
    pub antigravity_account_id: Option<uuid::Uuid>,
    pub operation: OperationId,
    pub kind: ProviderOperationKind,
    pub stage: ProviderOperationStage,
    pub target: Option<SessionRef>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredUncertainOperationsScan {
    pub operations: Vec<StoredUncertainOperation>,
    pub skipped_legacy_unpinned_creates: usize,
}

#[cfg(test)]
#[path = "provider_operation_record_test.rs"]
mod tests;
