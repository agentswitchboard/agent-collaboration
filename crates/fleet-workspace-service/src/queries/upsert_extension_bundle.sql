INSERT INTO workspace_extension_bundles
    (bundle_id, workspace_id, bundle_revision, digest, bundle_json, updated_by_person_id, created_at, updated_at)
VALUES (?1,?2,?3,?4,?5,?6,?7,?7)
ON CONFLICT(workspace_id) DO UPDATE SET
    bundle_revision=excluded.bundle_revision, digest=excluded.digest,
    bundle_json=excluded.bundle_json, updated_by_person_id=excluded.updated_by_person_id,
    updated_at=excluded.updated_at
WHERE workspace_extension_bundles.bundle_revision=excluded.bundle_revision-1
