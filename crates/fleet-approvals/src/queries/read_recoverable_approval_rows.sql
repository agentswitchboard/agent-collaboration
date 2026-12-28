SELECT requests.*, provenance.origin_kind AS provenance_origin_kind,
       provenance.machine_id AS provenance_machine_id,
       provenance.workspace_id AS provenance_workspace_id,
       holder.workspace_id AS holder_workspace_id
FROM approval_lifecycle_requests AS requests
LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id
LEFT JOIN actor_machine_sessions AS holder
    ON holder.central_session_id = requests.holder_session_id
WHERE requests.organization_id = ?1 AND requests.machine_id = ?2 AND requests.enrollment_id = ?3
  AND router_run_id = ?4
  AND requests.approval_row_id > ?7
  AND (record_state = 'waiting' OR (record_state = 'ended' AND delivery_state = 'owed'))
  AND ((record_state = 'waiting' AND deadline_ms <= ?5)
       OR (record_state = 'ended' AND delivery_state = 'owed'
           AND (ended_at IS NULL OR (?6 IS NOT NULL AND ended_at > ?6))))
ORDER BY requests.approval_row_id
LIMIT ?8
