SELECT s.*,a.approved_by_person_id,k.kid,k.ml_dsa_65_public_key_b64
-- Seek each visibility class independently. SQLite merges two machine-ordered
-- streams, sorting only within one machine (one scope and at most five harnesses).
FROM (
  SELECT * FROM machine_harness_snapshots INDEXED BY idx_machine_harness_snapshots_org_owner
  WHERE organization_id=?1 AND owner_person_id IS NULL
  UNION ALL
  SELECT * FROM machine_harness_snapshots INDEXED BY idx_machine_harness_snapshots_org_owner
  WHERE organization_id=?1 AND owner_person_id=?7
) AS s
CROSS JOIN login_machine_approvals a ON a.approval_id=s.enrollment_id AND a.machine_id=s.machine_id AND a.state='enrolled'
CROSS JOIN login_machines m ON m.machine_id=s.machine_id AND m.state='enrolled' AND m.enrollment_generation=a.base_generation+1
LEFT JOIN machine_handoff_keys k ON k.organization_id=s.organization_id AND k.machine_id=s.machine_id AND k.enrollment_id=s.enrollment_id
WHERE s.organization_id=?1 AND (s.machine_id,s.harness,s.scope_key)>(?2,?3,?4)
AND s.machine_id>=max(?2,?5) AND (?5='' OR s.machine_id=?5) AND (?6='' OR s.harness=?6)
AND (?8=1 OR a.approved_by_person_id=?7 OR EXISTS (
        SELECT 1 FROM login_machine_allowances l
        JOIN workspace_members p ON p.workspace_id=l.workspace_id AND p.person_id=?7 AND p.state='active'
        JOIN directory_workspaces d ON d.workspace_id=l.workspace_id AND d.state='active'
        WHERE l.machine_id=s.machine_id AND l.state='active'
    ))
ORDER BY s.machine_id,s.harness,s.scope_key LIMIT ?9
