SELECT bundle_json, bundle_revision, digest, updated_by_person_id, updated_at
FROM workspace_extension_bundles WHERE workspace_id=?1
