UPDATE workspace_extension_projections SET state='drifted', updated_at=?2
WHERE workspace_id=?1 AND state='projected'
