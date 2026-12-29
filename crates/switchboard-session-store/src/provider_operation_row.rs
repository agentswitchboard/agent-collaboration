use super::{
    OperationId, ProviderOperationRecord, ProviderOperationStoreError, SessionRef, decode_binding,
    decode_enum, decode_pin, validate_record,
};
pub(super) struct StoredProviderOperationRow {
    pub(super) antigravity_account_id: Option<String>,
    pub(super) caller_central_session_id: Option<String>,
    pub(super) turn_id: Option<String>,
    pub(super) history_id: Option<String>,
    pub(super) operation_id: String,
    pub(super) operation_kind: String,
    pub(super) binding_json: String,
    pub(super) target_service_id: Option<String>,
    pub(super) target_endpoint_id: Option<String>,
    pub(super) target_session_id: Option<String>,
    pub(super) stage: String,
    pub(super) effect: String,
    pub(super) reconciliation_state: String,
    pub(super) admitted_at_ms: i64,
    pub(super) dispatched_at_ms: Option<i64>,
    pub(super) terminal_at_ms: Option<i64>,
    pub(super) terminal_stop_reason: Option<String>,
    pub(super) updated_at_ms: i64,
}

pub(super) fn decode_operation_target(
    service_id: Option<String>,
    endpoint_id: Option<String>,
    session_id: Option<String>,
) -> Result<Option<SessionRef>, ProviderOperationStoreError> {
    Ok(match (service_id, endpoint_id, session_id) {
        (None, None, None) => None,
        (Some(service_id), Some(endpoint_id), Some(session_id)) => Some(SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: collaboration_protocol::UuidIdentity::try_from(service_id)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                endpoint_id: collaboration_protocol::EndpointId::try_from(endpoint_id)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            },
            session_id: collaboration_protocol::SessionId::try_from(session_id)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        }),
        _ => return Err(ProviderOperationStoreError::InvalidRecord),
    })
}

pub(super) fn decode_record(
    row: StoredProviderOperationRow,
) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
    let target = decode_operation_target(
        row.target_service_id,
        row.target_endpoint_id,
        row.target_session_id,
    )?;
    let record = ProviderOperationRecord {
        caller_central_session_id: row
            .caller_central_session_id
            .map(workspace_ids::CentralSessionId::try_from)
            .transpose()
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        turn_id: row.turn_id,
        history_id: super::decode_pin(row.history_id)?,
        antigravity_account_id: decode_pin(row.antigravity_account_id)?,
        operation_id: OperationId::try_from(row.operation_id)
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        operation_kind: decode_enum(row.operation_kind)?,
        binding: decode_binding(&row.binding_json)?,
        target,
        stage: decode_enum(row.stage)?,
        effect: decode_enum(row.effect)?,
        reconciliation_state: decode_enum(row.reconciliation_state)?,
        admitted_at_ms: row.admitted_at_ms,
        dispatched_at_ms: row.dispatched_at_ms,
        terminal_at_ms: row.terminal_at_ms,
        terminal_stop_reason: row.terminal_stop_reason.map(decode_enum).transpose()?,
        updated_at_ms: row.updated_at_ms,
    };
    validate_record(&record)?;
    Ok(record)
}
