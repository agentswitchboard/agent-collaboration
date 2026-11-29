INSERT INTO login_used_client_link_jtis (jti, expires_at, created_at, updated_at)
SELECT ?1, ?2, ?3, ?3
WHERE NOT EXISTS (SELECT 1 FROM login_used_client_link_jtis WHERE jti = ?1)
