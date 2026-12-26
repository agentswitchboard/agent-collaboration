//! Stored uncertainty with the facts needed for live admission and reopen.

use super::{
    ProviderOperationStore, ProviderOperationStoreError, decode_binding, decode_enum, encode_enum,
};
use collaboration_protocol::{
    ConversationBindingIdentity, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage,
};

use switchboard_session_store_contracts::{
    StoredUncertainOperation, StoredUncertainOperationsScan, decode_pin,
};
fn is_legacy_unpinned_antigravity_create(
    binding: &ProviderBindingIdentity,
    kind: ProviderOperationKind,
    pin: Option<uuid::Uuid>,
) -> bool {
    pin.is_none()
        && kind == ProviderOperationKind::ConversationCreate
        && binding.runtime.provider == collaboration_protocol::ProviderKind::Antigravity
}

impl ProviderOperationStore {
    pub async fn stored_uncertain_operations(
        &mut self,
        binding: &ProviderBindingIdentity,
    ) -> Result<Vec<StoredUncertainOperation>, ProviderOperationStoreError> {
        self.stored_uncertain_operations_scan(binding)
            .await
            .map(|scan| scan.operations)
    }

    pub async fn stored_uncertain_operations_scan(
        &mut self,
        binding: &ProviderBindingIdentity,
    ) -> Result<StoredUncertainOperationsScan, ProviderOperationStoreError> {
        let unknown = encode_enum(ProviderOperationEffect::Unknown)?;
        let candidates = sqlx::query!(
            "SELECT antigravity_account_id,operation_id,operation_kind,stage,binding_json,target_service_id,target_endpoint_id,target_session_id
             FROM provider_operations WHERE effect=?
                AND NOT ((operation_kind=? OR (operation_kind=? AND antigravity_account_id IS NOT NULL)) AND stage=? AND reconciliation_state=?)
             ORDER BY operation_id",
            unknown,
            encode_enum(ProviderOperationKind::ConversationPrompt)?,
            encode_enum(ProviderOperationKind::ConversationCreate)?,
            encode_enum(ProviderOperationStage::Terminal)?,
            encode_enum(collaboration_protocol::ProviderReconciliationState::NotReconcilable)?,
        )
        .fetch_all(&mut self.connection)
        .await?;
        let mut rows = Vec::new();
        let mut skipped_legacy_unpinned_creates = 0;
        for candidate in candidates {
            let identity = decode_binding(&candidate.binding_json)?;
            let stored = match &identity {
                ConversationBindingIdentity::CodexAcp { .. } => continue,
                ConversationBindingIdentity::ExternalProvider { binding: stored }
                    if stored.endpoint != binding.endpoint
                        || stored.runtime.provider != binding.runtime.provider
                        || stored.generation != binding.generation =>
                {
                    continue;
                }
                ConversationBindingIdentity::SavedSession { .. } => None,
                ConversationBindingIdentity::ExternalProvider { binding: stored } => Some(stored),
            };
            let target = super::decode_operation_target(
                candidate.target_service_id,
                candidate.target_endpoint_id,
                candidate.target_session_id,
            )?;
            let antigravity_account_id = decode_pin(candidate.antigravity_account_id)?;
            let kind = decode_enum(candidate.operation_kind)?;
            let Some(stored) = stored else {
                super::validate_saved_binding(&identity, kind, target.as_ref())?;
                super::validate_create_pin(&identity, kind, antigravity_account_id)?;
                continue;
            };
            let operation = candidate
                .operation_id
                .try_into()
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let stage = decode_enum(candidate.stage)?;
            // An unpinned create cannot be routed. Never infer a profile or skip bad data.
            if is_legacy_unpinned_antigravity_create(stored, kind, antigravity_account_id) {
                skipped_legacy_unpinned_creates += 1;
                continue;
            }
            super::validate_create_pin(&identity, kind, antigravity_account_id)?;
            rows.push(StoredUncertainOperation {
                antigravity_account_id,
                operation,
                kind,
                stage,
                target,
            });
        }
        Ok(StoredUncertainOperationsScan {
            operations: rows,
            skipped_legacy_unpinned_creates,
        })
    }
}

#[cfg(test)]
#[path = "provider_uncertain_operations_test.rs"]
mod tests;
