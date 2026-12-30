SELECT r.action, r.outcome_json, r.side_session_id, s.state AS "state?"
FROM ephemeral_side_requests r
LEFT JOIN ephemeral_side_sessions s ON s.side_session_id = r.side_session_id AND s.owner_person_id = r.owner_person_id
WHERE r.request_id = ? AND r.owner_person_id = ?
