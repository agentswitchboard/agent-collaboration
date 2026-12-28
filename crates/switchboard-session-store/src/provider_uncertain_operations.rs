//! Stored uncertainty with the facts needed for live admission and reopen.

use super::{
    ProviderOperationStore, ProviderOperationStoreError, decode_binding, decode_enum, encode_enum,
};
use collaboration_protocol::{
    ConversationBindingIdentity, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage,
};
use switchboard_session_store_contracts::{StoredUncertainOperation, decode_pin};

impl ProviderOperationStore {
    /// The unknown outcomes that can hold other work back. The query lets some
    /// starts through; `unknown_outcome_blocks` is the rule.
    pub async fn stored_uncertain_operations(
        &mut self,
        binding: &ProviderBindingIdentity,
    ) -> Result<Vec<StoredUncertainOperation>, ProviderOperationStoreError> {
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
        for candidate in candidates {
            let kind: ProviderOperationKind = decode_enum(candidate.operation_kind)?;
            if !kind.unknown_outcome_blocks() {
                continue;
            }
            let identity = decode_binding(&candidate.binding_json)?;
            let of_this_program = match &identity {
                ConversationBindingIdentity::CodexAcp { .. } => continue,
                ConversationBindingIdentity::ExternalProvider { binding: stored }
                    if stored.endpoint != binding.endpoint
                        || stored.runtime.provider != binding.runtime.provider
                        || stored.generation != binding.generation =>
                {
                    continue;
                }
                ConversationBindingIdentity::SavedSession { .. } => false,
                ConversationBindingIdentity::ExternalProvider { .. } => true,
            };
            let target = super::decode_operation_target(
                candidate.target_service_id,
                candidate.target_endpoint_id,
                candidate.target_session_id,
            )?;
            let antigravity_account_id = decode_pin(candidate.antigravity_account_id)?;
            super::validate_create_pin(&identity, kind, antigravity_account_id)?;
            if !of_this_program {
                super::validate_saved_binding(&identity, kind, target.as_ref())?;
                continue;
            }
            let operation = candidate
                .operation_id
                .try_into()
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let stage = decode_enum(candidate.stage)?;
            rows.push(StoredUncertainOperation {
                antigravity_account_id,
                operation,
                kind,
                stage,
                target,
            });
        }
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "provider_uncertain_operations_test.rs"]
mod tests;
