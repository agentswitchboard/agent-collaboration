SELECT st.host_workspace_id, st.thread_id, st.invited_workspace_id,
       st.collaboration_id, st.invited_by_person_id, st.invited_at,
       c.workspace_a_id, c.workspace_b_id, c.state,
       c.proposed_by_workspace_id, c.proposed_by_person_id,
       c.accepted_by_workspace_id, c.accepted_by_person_id, c.accepted_at,
       c.revoked_by_workspace_id, c.revoked_by_person_id, c.revoked_at,
       c.created_at, c.updated_at
FROM workspace_shared_threads st
JOIN workspace_collaborations c
  ON c.collaboration_id = st.collaboration_id
WHERE st.invited_workspace_id = ?1
  AND (?2 IS NULL OR st.host_workspace_id = ?2)
  AND (st.thread_id, st.host_workspace_id, st.invited_workspace_id) > (?3, ?4, ?5)
ORDER BY st.thread_id ASC, st.host_workspace_id ASC, st.invited_workspace_id ASC
LIMIT ?6
