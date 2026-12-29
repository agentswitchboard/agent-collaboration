DELETE FROM rex_pane_bindings
WHERE agent_session_id = (
    SELECT agent_session_id FROM session_credentials WHERE central_session_id = ?
)
