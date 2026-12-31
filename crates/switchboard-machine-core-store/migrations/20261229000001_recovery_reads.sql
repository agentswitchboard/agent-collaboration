CREATE INDEX pending_admissions_by_expiry ON pending_session_admissions(expires_at);
CREATE INDEX pending_admissions_by_creation ON pending_session_admissions(created_at,pending_admission_id);
CREATE INDEX workspace_defaults_by_folder ON workspace_defaults(folder_path);

-- Keep the caller's newest answers first. Late answers have no known answer time.
CREATE INDEX outbox_by_caller_answer ON outbox_items (
    caller_json, CASE WHEN item_state = 'unconfirmed' THEN NULL ELSE updated_at END DESC, request_id DESC
) WHERE item_state IN ('answered','refused') OR (item_state = 'unconfirmed' AND outcome_json IS NOT NULL);
