INSERT INTO actor_machine_sessions (
    central_session_id,
    launch_machine_id,
    launch_enrollment_id,
    launch_agent_session_id,
    current_machine_id,
    current_enrollment_id,
    current_agent_session_id,
    attachment_generation,
    workspace_id,
    agent_program,
    session_kind,
    creator_kind,
    creator_actor_id,
    created_by_person_id,
    secret_hash,
    secret_binding_state,
    session_state,
    registered_at,
    created_at,
    updated_at
)
VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, 'unconfirmed', 'active', ?, ?, ?)
