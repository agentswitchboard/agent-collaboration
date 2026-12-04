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
WHERE b.bot_id = ?1
