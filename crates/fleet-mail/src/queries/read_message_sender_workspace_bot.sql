SELECT ai.actor_kind FROM actor_workspace_bots b JOIN actor_identities ai ON ai.actor_id = b.bot_id WHERE b.bot_id = ?1
