SELECT binding_id AS "binding_id!", agent_session_id, machine_id, agent_program, rex_server,
    rex_block_id, rex_session_id, rex_instance_id, program_pid, program_started_at_ms, program_name,
    created_at, updated_at
FROM rex_pane_bindings
ORDER BY binding_id
