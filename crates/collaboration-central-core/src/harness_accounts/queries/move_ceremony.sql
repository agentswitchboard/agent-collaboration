UPDATE machine_onboarding_ceremonies
SET state=?,challenge_json=?,last_error_code=?,updated_at=?
WHERE ceremony_id=? AND organization_id=? AND enrollment_id=? AND state=?
