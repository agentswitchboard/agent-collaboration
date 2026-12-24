UPDATE workspace_extension_projections
SET observed_revision=?5, observed_digest=?6, state=?7, last_error_code=?8, updated_at=?9
WHERE workspace_id=?1 AND machine_id=?2 AND harness=?3 AND target_revision=?4
AND EXISTS (SELECT 1 FROM workspace_extension_bundles WHERE workspace_id=?1 AND bundle_revision=?4)
