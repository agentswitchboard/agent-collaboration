SELECT CAST(service_id AS BLOB) AS "service_id!: Vec<u8>",
       CAST(endpoint_id AS BLOB) AS "endpoint_id!: Vec<u8>",
       CAST(child_session_id AS BLOB) AS "child_session_id!: Vec<u8>"
FROM ephemeral_side_sessions
WHERE state = 'active' AND service_id = ? AND endpoint_id = ? AND parent_session_id = ?
ORDER BY rowid LIMIT 64 OFFSET ?
