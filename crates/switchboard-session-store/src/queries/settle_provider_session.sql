INSERT INTO provider_session_records (
    target_service_id,target_endpoint_id,target_session_id,
    working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
    requested_mode,requested_model,requested_effort,work_roots_json,scratch_folder,provider_resume_session_id,empty_unprompted,antigravity_account_id
) SELECT ?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?
WHERE NOT EXISTS (
    SELECT 1 FROM provider_session_records
    WHERE target_session_id=? AND registration_phase IS NOT NULL
      AND NOT (target_service_id=? AND target_endpoint_id=?
          AND registration_phase='registered' AND ?)
)
ON CONFLICT(target_service_id,target_endpoint_id,target_session_id) DO UPDATE SET
    working_directory=excluded.working_directory,
    requested_policy_json=excluded.requested_policy_json,
    approver_json=excluded.approver_json,
    updated_at_ms=excluded.updated_at_ms,
    requested_mode=COALESCE(excluded.requested_mode,provider_session_records.requested_mode),
    requested_model=COALESCE(excluded.requested_model,provider_session_records.requested_model),
    requested_effort=CASE
        WHEN excluded.requested_model IS NOT NULL
         AND excluded.requested_model IS NOT provider_session_records.requested_model
        THEN excluded.requested_effort
        ELSE COALESCE(excluded.requested_effort,provider_session_records.requested_effort)
    END,
    work_roots_json=COALESCE(excluded.work_roots_json,provider_session_records.work_roots_json),
    empty_unprompted=CASE WHEN excluded.provider_resume_session_id IS NULL
        THEN provider_session_records.empty_unprompted ELSE 0 END,
    provider_resume_session_id=COALESCE(excluded.provider_resume_session_id,provider_session_records.provider_resume_session_id),
    scratch_folder=COALESCE(excluded.scratch_folder,provider_session_records.scratch_folder),
    antigravity_account_id=COALESCE(excluded.antigravity_account_id,provider_session_records.antigravity_account_id)
 WHERE provider_session_records.antigravity_account_id IS excluded.antigravity_account_id
   AND provider_session_records.desired_state='open' AND provider_session_records.closed_at_ms IS NULL
