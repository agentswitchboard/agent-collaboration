SELECT approval_id, workspace_id, requester_person_id, requester_org_revision, requester_person_revision, state, resolution_reason, decided_by_person_id, decided_at, expires_at, detail_json, created_at, updated_at
FROM durable_action_approvals
WHERE approval_id = ?1 AND kind = 'session_admission'
