SELECT override_id,scope_kind,scope_id,harness_kind,model_specific AS "model_specific!: i64",model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM (
SELECT * FROM (SELECT override_id,scope_kind,scope_id,harness_kind,0 AS model_specific,'' AS model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_overrides
WHERE (scope_kind,scope_id,harness_kind)>(COALESCE(?1,''),COALESCE(?2,''),COALESCE(?3,''))
ORDER BY scope_kind,scope_id,harness_kind LIMIT ?5)
UNION ALL
SELECT * FROM (SELECT override_id,scope_kind,scope_id,harness_kind,1 AS model_specific,model_key,enabled,every_minutes,for_hours,max_pings,created_at,updated_at FROM keep_warm_model_overrides
WHERE (scope_kind,scope_id,harness_kind,model_key)>(COALESCE(?1,''),COALESCE(?2,''),COALESCE(?3,''),COALESCE(?4,''))
ORDER BY scope_kind,scope_id,harness_kind,model_key LIMIT ?5)
) ORDER BY scope_kind,scope_id,harness_kind,model_key LIMIT ?5
