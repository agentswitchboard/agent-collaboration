//! Stored uncertainty with the facts needed for live admission and reopen.

use super::{
    ProviderOperationStore, ProviderOperationStoreError, decode_binding, decode_enum, encode_enum,
};
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, SessionRef,
};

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
            let ConversationBindingIdentity::ExternalProvider { binding: stored } =
                decode_binding(&candidate.binding_json)?
            else {
                continue;
            };
            if stored.endpoint != binding.endpoint
                || stored.runtime.provider != binding.runtime.provider
                || stored.generation != binding.generation
            {
                continue;
            }
            let target = match (
                candidate.target_service_id,
                candidate.target_endpoint_id,
                candidate.target_session_id,
            ) {
                (None, None, None) => None,
                (Some(service_id), Some(endpoint_id), Some(session_id)) => Some(SessionRef {
                    endpoint: collaboration_protocol::EndpointRef {
                        service_id: service_id
                            .try_into()
                            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                        endpoint_id: endpoint_id
                            .try_into()
                            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                    },
                    session_id: session_id
                        .try_into()
                        .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                }),
                _ => return Err(ProviderOperationStoreError::InvalidRecord),
            };
            let antigravity_account_id =
                crate::provider_operation_record::decode_pin(candidate.antigravity_account_id)?;
            let kind = decode_enum(candidate.operation_kind)?;
            let operation = candidate
                .operation_id
                .try_into()
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let stage = decode_enum(candidate.stage)?;
            // An unpinned create cannot be routed. Never infer a profile or skip bad data.
            if is_legacy_unpinned_antigravity_create(&stored, kind, antigravity_account_id) {
                skipped_legacy_unpinned_creates += 1;
                continue;
            }
            super::validate_create_pin(
                &ConversationBindingIdentity::ExternalProvider { binding: stored },
                kind,
                antigravity_account_id,
            )?;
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
