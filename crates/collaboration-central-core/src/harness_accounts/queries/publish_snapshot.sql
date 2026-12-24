INSERT INTO machine_harness_snapshots(snapshot_id,organization_id,machine_id,enrollment_id,router_run_id,harness,scope_key,owner_person_id,snapshot_revision,observed_at_ms,snapshot_json,created_at,updated_at)
VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)
ON CONFLICT(organization_id,machine_id,harness,scope_key)
DO UPDATE SET enrollment_id=excluded.enrollment_id,router_run_id=excluded.router_run_id,snapshot_revision=excluded.snapshot_revision,observed_at_ms=excluded.observed_at_ms,snapshot_json=excluded.snapshot_json,owner_person_id=excluded.owner_person_id,updated_at=excluded.updated_at
WHERE enrollment_id<>excluded.enrollment_id OR router_run_id<>excluded.router_run_id OR snapshot_revision<excluded.snapshot_revision
