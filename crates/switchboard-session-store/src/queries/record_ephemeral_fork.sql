INSERT INTO ephemeral_side_forks
    (fork_id, service_id, endpoint_id, harness_session_id, created_at, updated_at)
VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT (service_id, endpoint_id, harness_session_id)
DO UPDATE SET updated_at = excluded.updated_at
