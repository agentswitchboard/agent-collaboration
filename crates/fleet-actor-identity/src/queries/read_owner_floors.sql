SELECT o.state AS org_state, o.minimum_revision AS org_revision, p.state AS person_state, p.minimum_revision AS person_revision
FROM signin_authorization_floors o
LEFT JOIN signin_person_authorization_floors p ON p.organization_id = o.id AND p.person_id = ?2
WHERE o.id = ?1
