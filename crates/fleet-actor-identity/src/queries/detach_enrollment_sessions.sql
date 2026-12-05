UPDATE actor_machine_sessions
SET session_state = 'detached',
    updated_at = ?
WHERE current_machine_id = ?
  AND current_enrollment_id = ?
  AND session_state = 'active'
