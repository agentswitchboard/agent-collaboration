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
            .fetch_all(self.connection_mut().await?)
            .await?;
        let mut rows = Vec::new();
        let mut surrogate = 0_u64;
        for candidate in candidates {
            let Some(row) = self
                .uncertain_for_binding(&candidate, binding, &mut surrogate)
                .await
                .inspect_err(|_| {
                    tracing::warn!(
                        table = "provider_operations",
                        row_id = "unreadable",
                        reason = "invalid_uncertainty"
                    );
                })?
            else {
                continue;
            };
            rows.push(row);
        }
        Ok(rows)
    }

    async fn uncertain_for_binding(
        &mut self,
        row: &sqlx::sqlite::SqliteRow,
        binding: &ProviderBindingIdentity,
        surrogate: &mut u64,
    ) -> Result<Option<StoredUncertainOperation>, ProviderOperationStoreError> {
        use sqlx::Row;
        let kind = row
            .try_get("operation_kind")
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            .and_then(decode_enum::<ProviderOperationKind>);
        if kind
            .as_ref()
            .is_ok_and(|kind| !kind.unknown_outcome_blocks())
        {
            return Ok(None);
        }
        let identity = row
            .try_get("binding_json")
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            .and_then(decode_binding);
        match &identity {
            Ok(ConversationBindingIdentity::CodexAcp { .. }) => return Ok(None),
            Ok(ConversationBindingIdentity::ExternalProvider { binding: stored })
                if stored.endpoint != binding.endpoint
                    || stored.runtime.provider != binding.runtime.provider
                    || stored.generation != binding.generation =>
            {
                return Ok(None);
            }
            _ => {}
        }

        // A BLOB spelling a valid target can only identify a blocker. It cannot
        // supply a recoverable operation or authorize a saved-session read.
        let mut damaged_target = false;
        let mut target_part =
            |column: &str| -> Result<Option<String>, ProviderOperationStoreError> {
                if let Ok(value) = row.try_get::<Option<String>, _>(column) {
                    return Ok(value);
                }
                damaged_target = true;
                let bytes = row
                    .try_get::<&[u8], _>(column)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
                Ok(Some(text.to_owned()))
            };
        let target = super::decode_operation_target(
            target_part("target_service_id")?,
            target_part("target_endpoint_id")?,
            target_part("target_session_id")?,
        )?;
        let pin = row
            .try_get("antigravity_account_id")
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            .and_then(|value| decode_pin(value).map_err(ProviderOperationStoreError::from));
        // Offline saved operations must validate against their own endpoint.
        if let Ok(saved @ ConversationBindingIdentity::SavedSession { .. }) = &identity {
            if damaged_target {
                return Err(ProviderOperationStoreError::InvalidRecord);
            }
            let kind = kind?;
            super::validate_create_pin(saved, kind, pin?)?;
            super::validate_saved_binding(saved, kind, target.as_ref())?;
            return Ok(None);
        }
        if target
            .as_ref()
            .is_some_and(|session| session.endpoint != binding.endpoint)
        {
            return if identity.is_err() {
                Ok(None)
            } else {
                Err(ProviderOperationStoreError::InvalidRecord)
            };
        }

        let operation = row
            .try_get::<String, _>("operation_id")
            .ok()
            .and_then(|id| collaboration_protocol::OperationId::try_from(id).ok());
        let stage = row
            .try_get("stage")
            .ok()
            .and_then(|value| decode_enum::<ProviderOperationStage>(value).ok());
        if !damaged_target
            && let (Some(operation), Ok(identity), Ok(kind), Ok(pin), Some(stage)) =
                (operation.clone(), identity, kind, pin, stage)
            && super::validate_create_pin(&identity, kind, pin).is_ok()
        {
            return Ok(Some(StoredUncertainOperation {
                unreadable: false,
                operation,
                kind,
                antigravity_account_id: pin,
                stage,
                target,
            }));
        }

        // Without a complete target the dispatch gate cannot safely scope the damage.
        let session = target.ok_or(ProviderOperationStoreError::InvalidRecord)?;
        let operation = if let Some(operation) = operation {
            operation
        } else {
            // Reserve a unique in-memory UUIDv7 even for a broken primary key.
            loop {
                *surrogate = surrogate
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
        tracing::warn!(
            table = "provider_operations",
            row_id = "unreadable",
            reason = "invalid_uncertainty",
            "unreadable unknown outcome blocks session"
        );
        Ok(Some(StoredUncertainOperation {
            unreadable: true,
            operation,
            kind: ProviderOperationKind::ConversationPrompt,
            stage: ProviderOperationStage::MayHaveDispatched,
            antigravity_account_id: None,
            target: Some(session),
        }))
    }
}

#[cfg(test)]
#[path = "provider_uncertain_operations_test.rs"]
mod tests;

#[cfg(test)]
#[path = "uncertain_operations_cost_test.rs"]
mod cost_tests;
