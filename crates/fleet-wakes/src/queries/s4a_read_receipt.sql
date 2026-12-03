SELECT operation_id, caller_scope, operation_kind, request_fingerprint, reply_json, created_at,
       updated_at
FROM automation_operation_receipts
WHERE operation_id = ?1;
