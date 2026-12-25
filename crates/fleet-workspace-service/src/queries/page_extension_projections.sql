SELECT projection_id,machine_id,harness,target_revision,observed_revision,observed_digest,state,last_error_code,updated_at
FROM workspace_extension_projections
WHERE workspace_id=?1 AND (machine_id,harness)>(?2,?3)
ORDER BY machine_id,harness LIMIT ?4
