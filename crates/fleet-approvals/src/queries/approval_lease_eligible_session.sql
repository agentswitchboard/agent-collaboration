SELECT central_session_id
FROM actor_machine_sessions s
WHERE s.central_session_id=? AND s.workspace_id=? AND s.session_kind='ordinary'
AND s.session_state='active' AND NOT EXISTS(SELECT 1
FROM actor_delegates d
WHERE d.delegate_session_id=s.central_session_id)
