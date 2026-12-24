UPDATE workspace_extension_projections
SET state='failed', last_error_code='dispatch_failed', updated_at=?5
WHERE workspace_id=?1 AND machine_id=?2 AND harness=?3 AND target_revision=?4 AND state='syncing'
