INSERT INTO workspace_extension_projections
    (projection_id, workspace_id, machine_id, harness, target_revision, state, created_at, updated_at)
SELECT ?1,?2,?3,?4,?5,'syncing',?6,?6
WHERE EXISTS (SELECT 1 FROM workspace_extension_bundles WHERE workspace_id=?2 AND bundle_revision=?5)
ON CONFLICT(workspace_id,machine_id,harness) DO UPDATE SET
    target_revision=excluded.target_revision, state='syncing', last_error_code=NULL, updated_at=excluded.updated_at
