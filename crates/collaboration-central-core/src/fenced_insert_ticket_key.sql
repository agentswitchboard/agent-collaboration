INSERT INTO ticket_signing_keys (id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, wrapped_seed, kek_id, last_issued_expires_at_ms, staged_at_ms, activated_at_ms, graced_at_ms, retired_at_ms, revoked_at_ms, created_at, updated_at)
SELECT ?, ?, ?, ?, 'staged', 1, ?, ?, ?, NULL, ?, NULL, NULL, NULL, NULL, ?, ?
WHERE EXISTS (SELECT 1 FROM org_kek_commit_floor WHERE singleton_slot = 'org' AND kek_commit_floor_generation <= ?)
