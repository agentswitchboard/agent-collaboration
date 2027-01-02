WITH request_context AS (SELECT ?1 AS workspace, ?3 AS second_id, ?4 AS actor)
SELECT 'deliverable' AS row_kind, json_object(
    'deliverableId', d.deliverable_id, 'projectId', d.project_id, 'title', d.title, 'status', d.status
) AS payload FROM workspace_deliverables d WHERE d.deliverable_id=?2
UNION ALL
SELECT 'project', json_object(
    'projectId', p.project_id, 'areaId', p.area_id, 'title', p.title, 'description', p.description,
    'status', p.status, 'lead', (SELECT holder FROM workspace_project_roles r
        WHERE r.project_id=p.project_id AND r.role='lead' AND r.ended_at IS NULL)
) FROM workspace_projects p
WHERE p.project_id=(SELECT project_id FROM workspace_deliverables WHERE deliverable_id=?2)
UNION ALL
SELECT 'issue', json_object(
    'issueId', i.issue_id, 'deliverableId', i.deliverable_id, 'title', i.title, 'status', i.status
) FROM workspace_issues i WHERE i.deliverable_id=?2
UNION ALL
SELECT 'highWater', CAST(COALESCE(MAX(position),0) AS TEXT) FROM workspace_changes;
