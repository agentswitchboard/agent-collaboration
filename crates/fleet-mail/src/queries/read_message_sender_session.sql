SELECT a.actor_kind,
       coalesce(s.current_machine_id, '') AS "machine_id!",
       coalesce(s.current_agent_session_id, '') AS "agent_session_id!",
       coalesce(p.person_id, '') AS "person_id!"
FROM actor_identities a
LEFT JOIN actor_machine_sessions s ON s.central_session_id = a.actor_id
LEFT JOIN actor_persons p ON p.actor_id = a.actor_id
WHERE a.actor_id = ?
