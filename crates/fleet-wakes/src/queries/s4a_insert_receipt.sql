INSERT INTO automation_operation_receipts(
    operation_id, caller_scope, operation_kind, request_fingerprint, reply_json, created_at,
    updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6);
