UPDATE actor_machine_sessions SET secret_binding_state='confirmed', updated_at=?
WHERE central_session_id=? AND session_state='active' AND secret_binding_state='unconfirmed' AND secret_hash=? AND attachment_generation=?
