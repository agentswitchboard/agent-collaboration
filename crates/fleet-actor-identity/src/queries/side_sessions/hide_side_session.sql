UPDATE actor_machine_sessions SET is_ephemeral=1 WHERE central_session_id=? AND is_ephemeral=0 AND session_state='active'
