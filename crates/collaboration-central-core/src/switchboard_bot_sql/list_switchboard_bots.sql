SELECT b.bot_id,
       a.actor_kind,
       b.workspace_id,
       b.display_name,
       b.harness_kind,
       b.bot_state,
       b.registered_by_person_id,
       b.revoked_by_person_id,
       b.revoked_at,
       b.created_at,
       b.updated_at
FROM actor_switchboard_bots b
JOIN actor_identities a ON a.actor_id = b.bot_id
WHERE (?1 IS NULL OR b.workspace_id = ?1)
  AND (?2 IS NULL OR b.bot_state = ?2)
  AND (?3 IS NULL OR b.bot_id > ?3)
ORDER BY b.bot_id ASC
LIMIT ?4
