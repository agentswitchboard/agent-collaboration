SELECT target_session_id, working_directory, requested_policy_json, desired_state, closed_at_ms,
       created_by_json, approver_json, updated_at_ms,
       requested_mode, requested_model, requested_effort, work_roots_json, scratch_folder, provider_resume_session_id, empty_unprompted, antigravity_account_id,
       registration_phase, registration_attachment_json, registration_launch_json,
       central_session_id, central_settlement_json
FROM provider_session_records
WHERE target_service_id = ? AND target_endpoint_id = ?
ORDER BY updated_at_ms DESC, target_session_id ASC
