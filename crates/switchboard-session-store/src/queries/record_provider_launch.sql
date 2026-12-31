INSERT INTO provider_session_records (
    target_service_id,target_endpoint_id,target_session_id,
    working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
    requested_mode,requested_model,requested_effort,work_roots_json,scratch_folder,empty_unprompted,antigravity_account_id,
    registration_phase,registration_attachment_json,registration_launch_json,parent_central_session_id
 ) SELECT ?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'launched',?,?,?
 WHERE NOT EXISTS (
    SELECT 1 FROM provider_session_records WHERE target_session_id=?
 )
