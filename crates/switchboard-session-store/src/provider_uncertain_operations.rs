//! Stored uncertainty with the facts needed for live admission and reopen.

use super::{
    ProviderOperationStore, ProviderOperationStoreError, decode_binding, decode_enum, encode_enum,
};
use collaboration_protocol::{
    ConversationBindingIdentity, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage,
};
use switchboard_session_store_contracts::{StoredUncertainOperation, decode_pin};

const UNCERTAIN: &str = "SELECT antigravity_account_id,operation_id,operation_kind,stage,binding_json,target_service_id,target_endpoint_id,target_session_id
             FROM provider_operations WHERE effect=?
                AND NOT ((operation_kind=? OR (operation_kind=? AND antigravity_account_id IS NOT NULL)) AND stage=? AND reconciliation_state=?)
             ORDER BY operation_id";

impl ProviderOperationStore {
    /// The unknown outcomes that can hold other work back. The query lets some
    /// starts through; `unknown_outcome_blocks` is the rule.
    pub async fn stored_uncertain_operations(
        &mut self,
        binding: &ProviderBindingIdentity,
    ) -> Result<Vec<StoredUncertainOperation>, ProviderOperationStoreError> {
        let unknown = encode_enum(ProviderOperationEffect::Unknown)?;
        let candidates = sqlx::query(UNCERTAIN)
            .bind(unknown)
            .bind(encode_enum(ProviderOperationKind::ConversationPrompt)?)
            .bind(encode_enum(ProviderOperationKind::ConversationCreate)?)
            .bind(encode_enum(ProviderOperationStage::Terminal)?)
            .bind(encode_enum(
                collaboration_protocol::ProviderReconciliationState::NotReconcilable,
            )?)
            .fetch_all(&mut self.connection)
            .await?;
        let mut rows = Vec::new();
        let mut incomplete = false;
        for candidate in candidates {
            match uncertain_for_binding(&candidate, binding) {
                Ok(Some(row)) => rows.push(row),
                Ok(None) => {}
                Err(_) => {
                    tracing::warn!(
                        table = "provider_operations",
                        row_id = "unreadable",
                        reason = "invalid_uncertainty"
                    );
                    incomplete = true;
                }
            }
        }
        // The supervisor seeds its dispatch gate once. An incomplete set of
        // blockers for this binding must never be cached as complete.
        if incomplete {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        Ok(rows)
    }
}

fn uncertain_for_binding(
    row: &sqlx::sqlite::SqliteRow,
    binding: &ProviderBindingIdentity,
) -> Result<Option<StoredUncertainOperation>, ProviderOperationStoreError> {
    use sqlx::Row;
    let kind = row
        .try_get("operation_kind")
        .map_err(ProviderOperationStoreError::from)
        .and_then(decode_enum::<ProviderOperationKind>);
    if kind
        .as_ref()
        .is_ok_and(|kind| !kind.unknown_outcome_blocks())
    {
        return Ok(None);
    }
    let identity = decode_binding(row.try_get("binding_json")?)?;
    match &identity {
        ConversationBindingIdentity::CodexAcp { .. } => return Ok(None),
        ConversationBindingIdentity::ExternalProvider { binding: stored }
            if stored.endpoint != binding.endpoint
                || stored.runtime.provider != binding.runtime.provider
                || stored.generation != binding.generation =>
        {
            return Ok(None);
        }
        ConversationBindingIdentity::SavedSession { .. }
        | ConversationBindingIdentity::ExternalProvider { .. } => {}
    }
    let kind = kind?;
    let target = super::decode_operation_target(
        row.try_get("target_service_id")?,
        row.try_get("target_endpoint_id")?,
        row.try_get("target_session_id")?,
    )?;
    let antigravity_account_id = decode_pin(row.try_get("antigravity_account_id")?)?;
    super::validate_create_pin(&identity, kind, antigravity_account_id)?;
    if matches!(identity, ConversationBindingIdentity::SavedSession { .. }) {
        super::validate_saved_binding(&identity, kind, target.as_ref())?;
        return Ok(None);
    }
    let operation = row
        .try_get::<String, _>("operation_id")?
        .try_into()
        .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
    let stage = decode_enum(row.try_get("stage")?)?;
    Ok(Some(StoredUncertainOperation {
        antigravity_account_id,
        operation,
        kind,
        stage,
        target,
    }))
}

#[cfg(test)]
#[path = "provider_uncertain_operations_test.rs"]
mod tests;

#[cfg(test)]
#[path = "uncertain_operations_cost_test.rs"]
mod cost_tests;
