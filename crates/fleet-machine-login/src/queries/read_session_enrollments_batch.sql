WITH requested(machine, enrollment) AS (
    SELECT DISTINCT json_extract(value, '$[0]'), json_extract(value, '$[1]')
    FROM json_each(?1)
)
SELECT a.approval_id, m.machine_id, a.base_generation, a.state, a.end_reason,
       a.machine_client_id, a.last_grant_at, a.ended_at,
       m.state AS machine_state, m.enrollment_generation
FROM requested r
JOIN login_machine_approvals a ON a.approval_id = r.enrollment AND a.machine_id = r.machine
LEFT JOIN login_machines m ON m.machine_id = a.machine_id
