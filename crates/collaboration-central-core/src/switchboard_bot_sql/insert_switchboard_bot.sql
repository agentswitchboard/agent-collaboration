INSERT INTO actor_switchboard_bots (
    bot_id,
    workspace_id,
    display_name,
    harness_kind,
    bot_state,
    registered_by_person_id,
    revoked_by_person_id,
    revoked_at,
    created_at,
    updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
