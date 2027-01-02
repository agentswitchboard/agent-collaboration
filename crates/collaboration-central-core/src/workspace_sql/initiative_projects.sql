WITH request_context AS (SELECT ?1 AS workspace, ?4 AS actor)
SELECT 'initiative' AS row_kind, json_object(
    'initiativeId', n.initiative_id, 'name', n.name, 'description', n.description, 'status', n.status,
    'projectIds', json((SELECT json_group_array(project_id) FROM (
        SELECT project_id FROM workspace_initiative_projects
        WHERE initiative_id=n.initiative_id ORDER BY ordinal
    )))
) AS payload FROM workspace_initiatives n WHERE n.initiative_id=?2
UNION ALL
SELECT 'project', json_object(
    'projectId', p.project_id, 'areaId', p.area_id, 'title', p.title,
    'description', p.description, 'status', p.status, 'lead', (
        SELECT holder FROM workspace_project_roles r
        WHERE r.project_id=p.project_id AND r.role='lead' AND r.ended_at IS NULL
    )
) FROM json_each(?3) ids CROSS JOIN workspace_projects p ON p.project_id=ids.value
UNION ALL
SELECT 'highWater', CAST(COALESCE(MAX(position),0) AS TEXT) FROM workspace_changes;
