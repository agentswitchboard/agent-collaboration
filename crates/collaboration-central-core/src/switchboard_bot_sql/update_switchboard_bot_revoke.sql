UPDATE actor_switchboard_bots
SET bot_state = ?1,
    revoked_by_person_id = ?2,
    revoked_at = ?3,
    updated_at = ?4
WHERE bot_id = ?5 AND bot_state = ?6
