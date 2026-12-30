SELECT expires_at_ms AS "expires_at_ms!" FROM ephemeral_side_sessions
WHERE state = 'active' AND expires_at_ms IS NOT NULL
ORDER BY expires_at_ms ASC LIMIT 1
