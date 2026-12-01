INSERT INTO actor_machine_sessions (central_session_id, machine_id, enrollment_id, agent_session_id, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, created_at, updated_at)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unconfirmed', 'active', ?, ?, ?)
