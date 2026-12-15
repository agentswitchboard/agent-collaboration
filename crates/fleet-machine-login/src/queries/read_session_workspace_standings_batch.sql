WITH requested(machine, workspace) AS (
    SELECT DISTINCT CAST(json_extract(value, '$[0]') AS TEXT), CAST(json_extract(value, '$[1]') AS TEXT)
    FROM json_each(?1)
)
SELECT r.machine AS "machine_id?: String", r.workspace AS "workspace_id?: String",
       w.state AS workspace_state, a.state AS allowance_state
FROM requested r
LEFT JOIN directory_workspaces w ON w.workspace_id = r.workspace
LEFT JOIN login_machine_allowances a ON a.machine_id = r.machine AND a.workspace_id = r.workspace
