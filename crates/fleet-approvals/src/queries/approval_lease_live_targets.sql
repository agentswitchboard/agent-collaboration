-- Literal predicates let SQLite seek the partial unique index for each target.
SELECT approval_grant_lease_id
FROM approval_grant_leases INDEXED BY approval_grant_leases_one_live_top_session
WHERE organization_id=?1 AND workspace_id=?2 AND ?3='top_session'
  AND target_kind='top_session' AND target_session_id=?4
  AND state IN ('pending_activation','active')
UNION ALL
SELECT approval_grant_lease_id
FROM approval_grant_leases INDEXED BY approval_grant_leases_one_live_workspace_root
WHERE organization_id=?1 AND workspace_id=?2 AND ?3='workspace_root'
  AND target_kind='workspace_root' AND target_session_id IS NULL AND ?4 IS NULL
  AND state IN ('pending_activation','active')
LIMIT 1
