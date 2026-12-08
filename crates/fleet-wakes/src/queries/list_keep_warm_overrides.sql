SELECT override_id,scope_kind,scope_id,harness_kind,model_specific,model_key,enabled,every_minutes,for_hours,created_at,updated_at FROM (
SELECT override_id,scope_kind,scope_id,harness_kind,0 AS model_specific,'' AS model_key,enabled,every_minutes,for_hours,created_at,updated_at FROM keep_warm_overrides
UNION ALL
SELECT override_id,scope_kind,scope_id,harness_kind,1 AS model_specific,model_key,enabled,every_minutes,for_hours,created_at,updated_at FROM keep_warm_model_overrides
) WHERE ?1 IS NULL OR (scope_kind,scope_id,harness_kind,model_key)>(?1,?2,?3,?4) ORDER BY scope_kind,scope_id,harness_kind,model_key LIMIT ?5
