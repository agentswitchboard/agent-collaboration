SELECT override_id,scope_kind,scope_id,harness_kind,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_overrides WHERE scope_kind=? AND scope_id=? AND harness_kind=?
