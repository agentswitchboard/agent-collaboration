UPDATE machine_onboarding_ceremonies INDEXED BY idx_machine_onboarding_active_single_flight
SET state='expired',challenge_json=NULL,updated_at=?
WHERE organization_id=? AND machine_id=? AND harness=? AND state IN ('pending_challenge','challenge_ready','envelope_relayed')
  AND state IN ('pending_challenge','challenge_ready') AND expires_at_ms<=?
