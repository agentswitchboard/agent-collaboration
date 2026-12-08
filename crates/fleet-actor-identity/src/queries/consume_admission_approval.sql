UPDATE durable_action_approvals
SET detail_json = ?1, updated_at = ?2
WHERE approval_id = ?3 AND kind = 'session_admission' AND state = 'approved' AND detail_json = ?4
