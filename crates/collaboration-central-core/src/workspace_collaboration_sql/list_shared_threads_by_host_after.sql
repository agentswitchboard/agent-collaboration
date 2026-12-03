SELECT st.host_workspace_id, st.thread_id, st.invited_workspace_id,
       st.collaboration_id, st.invited_by_person_id, st.invited_at
FROM workspace_shared_threads st
JOIN workspace_collaborations c
  ON c.collaboration_id = st.collaboration_id
WHERE st.host_workspace_id = ?1
  AND c.state = 'active'
  AND (?2 IS NULL OR st.invited_workspace_id = ?2)
  AND (st.thread_id, st.host_workspace_id, st.invited_workspace_id) > (?3, ?4, ?5)
ORDER BY st.thread_id ASC, st.host_workspace_id ASC, st.invited_workspace_id ASC
LIMIT ?6
