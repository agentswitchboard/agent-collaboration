SELECT desired_state, closed_at_ms, closed_count, registration_phase, attachment_generation,
       registration_attachment_json, registration_launch_json, central_session_id,
       central_settlement_json, working_directory, requested_policy_json, created_by_json,
       approver_json, updated_at_ms, requested_mode, requested_model, requested_effort, work_roots_json, scratch_folder, provider_resume_session_id, empty_unprompted,
       antigravity_account_id
FROM provider_session_records
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
