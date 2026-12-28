INSERT INTO rex_pane_bindings (
    binding_id, agent_session_id, machine_id, agent_program, rex_server, rex_block_id,
    rex_session_id, rex_instance_id, program_pid, program_started_at_ms, program_name,
    created_at, updated_at
)
SELECT ?, agent_session_id, machine_id, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?
FROM session_credentials
WHERE agent_session_id = ? AND machine_id = ? AND desired_state = 'open'
ON CONFLICT (agent_session_id) DO UPDATE SET
    binding_id = excluded.binding_id,
    machine_id = excluded.machine_id,
    agent_program = excluded.agent_program,
    rex_server = excluded.rex_server,
    rex_block_id = excluded.rex_block_id,
    rex_session_id = excluded.rex_session_id,
    rex_instance_id = excluded.rex_instance_id,
    program_pid = excluded.program_pid,
    program_started_at_ms = excluded.program_started_at_ms,
    program_name = excluded.program_name,
    updated_at = excluded.updated_at
