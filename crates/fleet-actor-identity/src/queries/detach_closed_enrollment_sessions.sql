UPDATE actor_machine_sessions INDEXED BY actor_machine_sessions_closed_by_enrollment
SET session_state = 'detached',
    updated_at = ?
WHERE current_machine_id = ?
  AND current_enrollment_id = ?
  AND session_state = 'closed'
