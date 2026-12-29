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
        .fetch_all(self.connection_mut().await?)
        .await?;
        let mut rows = Vec::new();
        let mut surrogate = 0_u64;
        for candidate in candidates {
            let identity = decode_binding(&candidate.binding_json);
            match &identity {
                Ok(ConversationBindingIdentity::CodexAcp { .. }) => continue,
                Ok(ConversationBindingIdentity::ExternalProvider { binding: stored })
                    if stored.endpoint != binding.endpoint
                        || stored.runtime.provider != binding.runtime.provider
                        || stored.generation != binding.generation =>
                {
                    continue;
                }

                _ => {}
            }
            let target = super::decode_operation_target(
                candidate.target_service_id,
                candidate.target_endpoint_id,
                candidate.target_session_id,
            )?;
            let kind = decode_enum::<ProviderOperationKind>(candidate.operation_kind);
            // Offline saved operations have no runtime binding. Validate against
            // their own recorded endpoint even during a different runtime's scan.
            if let Ok(saved @ ConversationBindingIdentity::SavedSession { .. }) = &identity {
                let kind = kind?;
                let pin = decode_pin(candidate.antigravity_account_id)?;
                super::validate_create_pin(saved, kind, pin)?;
                super::validate_saved_binding(saved, kind, target.as_ref())?;
                continue;
            }
            if identity.is_err()
                && target
                    .as_ref()
                    .is_some_and(|session| session.endpoint != binding.endpoint)
            {
                continue;
            }
            if target
                .as_ref()
                .is_some_and(|session| session.endpoint != binding.endpoint)
            {
                return Err(ProviderOperationStoreError::InvalidRecord);
            }

            if kind
                .as_ref()
                .is_ok_and(|kind| !kind.unknown_outcome_blocks())
                && identity.is_ok()
            {
                continue;
            }
            let operation =
                collaboration_protocol::OperationId::try_from(candidate.operation_id).ok();
            let metadata = (|| -> Result<_, ProviderOperationStoreError> {
                let kind = kind?;
                let pin = decode_pin(candidate.antigravity_account_id)?;
                super::validate_create_pin(&identity?, kind, pin)?;
                let stage: ProviderOperationStage = decode_enum(candidate.stage)?;
                Ok((kind, pin, stage))
            })();
            if let (Some(operation), Ok((kind, antigravity_account_id, stage))) =
                (operation.clone(), metadata)
            {
                rows.push(StoredUncertainOperation {
                    unreadable: false,
                    operation,
                    kind,
                    antigravity_account_id,
                    stage,
                    target,
                });
                continue;
            }
            let session = target.ok_or(ProviderOperationStoreError::InvalidRecord)?;
            // Admission needs a unique key even for a broken primary key. Reserve
            // an unused UUIDv7 in scan order, in memory only.
            let operation = if let Some(operation) = operation {
                operation
            } else {
                loop {
                    surrogate = surrogate
                        .checked_add(1)
                        .ok_or(ProviderOperationStoreError::InvalidRecord)?;
                    let key = format!("00000000-0000-7000-8000-{surrogate:012x}")
                        .try_into()
                        .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
                    if self.inspect(&key).await?.is_none() {
                        break key;
                    }
                }
            };
            tracing::warn!(operation = %operation.as_str(), session = ?session.session_id, "unreadable unknown outcome blocks session");
            rows.push(StoredUncertainOperation {
                unreadable: true,
                operation,
                kind: ProviderOperationKind::ConversationPrompt,
                stage: ProviderOperationStage::MayHaveDispatched,
                antigravity_account_id: None,
                target: Some(session),
            });
        }
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "provider_uncertain_operations_test.rs"]
mod tests;
