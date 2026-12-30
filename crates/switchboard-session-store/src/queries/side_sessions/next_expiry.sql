SELECT CAST(service_id AS BLOB) AS "service_id!: Vec<u8>",
       CAST(endpoint_id AS BLOB) AS "endpoint_id!: Vec<u8>",
       CAST(child_session_id AS BLOB) AS "child_session_id!: Vec<u8>"
FROM ephemeral_side_sessions
WHERE state = 'active' AND expires_at_ms IS NOT NULL
ORDER BY expires_at_ms, rowid LIMIT 1 OFFSET ?
