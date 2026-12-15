WITH requested(actor_id) AS (SELECT DISTINCT value FROM json_each(?1))
SELECT a.actor_id, a.actor_kind, s.current_machine_id AS machine_id,
       s.current_agent_session_id AS agent_session_id, s.title AS session_title,
       p.person_id
FROM requested r
JOIN actor_identities a ON a.actor_id = r.actor_id
LEFT JOIN actor_machine_sessions s ON s.central_session_id = a.actor_id
LEFT JOIN actor_persons p ON p.actor_id = a.actor_id
