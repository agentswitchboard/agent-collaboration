UPDATE machine_onboarding_ceremonies INDEXED BY idx_machine_onboarding_active_single_flight
SET state='unknown_outcome', updated_at=?
WHERE organization_id=? AND machine_id=?
  AND state IN ('pending_challenge','challenge_ready','envelope_relayed')
  AND state='envelope_relayed' AND router_run_id<>?
