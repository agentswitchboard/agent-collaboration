SELECT CAST(batch.key AS INTEGER) AS "batch_index!: i64"
FROM json_each(?1) batch
CROSS JOIN approval_grant_lease_activations a INDEXED BY approval_grant_lease_activations_run_pair
    ON a.approval_grant_lease_id=batch.value->>1 AND a.router_run_id=batch.value->>2
WHERE a.organization_id=?2 AND a.machine_id=batch.value->>3 AND a.enrollment_id=batch.value->>4
  AND a.activation_state='pending_arm' AND a.armed_at_ms IS NULL AND a.ended_at_ms IS NULL
