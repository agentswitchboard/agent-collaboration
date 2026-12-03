SELECT collaboration_id
FROM workspace_shared_threads
WHERE host_workspace_id = ?1 AND thread_id = ?2 AND invited_workspace_id = ?3
