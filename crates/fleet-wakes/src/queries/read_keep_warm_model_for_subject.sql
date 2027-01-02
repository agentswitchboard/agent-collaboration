SELECT override_id,scope_kind,scope_id,harness_kind,model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_model_overrides WHERE scope_kind='org' AND scope_id=?1 AND harness_kind=?4 AND model_key=?5
UNION ALL
SELECT override_id,scope_kind,scope_id,harness_kind,model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_model_overrides WHERE scope_kind='workspace' AND scope_id=?2 AND harness_kind=?4 AND model_key=?5
UNION ALL
SELECT override_id,scope_kind,scope_id,harness_kind,model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_model_overrides WHERE scope_kind='machine' AND scope_id=?3 AND harness_kind=?4 AND model_key=?5
