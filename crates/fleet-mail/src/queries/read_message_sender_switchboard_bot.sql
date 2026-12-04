SELECT ai.actor_kind FROM actor_switchboard_bots b JOIN actor_identities ai ON ai.actor_id = b.bot_id WHERE b.bot_id = ?1
