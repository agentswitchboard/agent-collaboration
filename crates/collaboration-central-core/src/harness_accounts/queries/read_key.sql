SELECT kid,ml_dsa_65_public_key_b64
FROM machine_handoff_keys
WHERE organization_id=? AND machine_id=? AND enrollment_id=?
