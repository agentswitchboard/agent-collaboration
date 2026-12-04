UPDATE switchboard_bot_internal_sessions
SET session_state = ?1,
    ended_at = ?2,
    updated_at = ?3
WHERE bot_session_id = ?4 AND bot_id = ?5 AND session_state = ?6
