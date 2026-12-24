SELECT s.*,a.approved_by_person_id,k.kid,k.ml_dsa_65_public_key_b64
FROM login_machine_allowances l
CROSS JOIN machine_harness_snapshots s ON s.organization_id=?1 AND s.machine_id=l.machine_id
CROSS JOIN login_machine_approvals a ON a.approval_id=s.enrollment_id AND a.machine_id=s.machine_id AND a.state='enrolled'
CROSS JOIN login_machines m ON m.machine_id=s.machine_id AND m.state='enrolled' AND m.enrollment_generation=a.base_generation+1
LEFT JOIN machine_handoff_keys k ON k.organization_id=s.organization_id AND k.machine_id=s.machine_id AND k.enrollment_id=s.enrollment_id
WHERE l.workspace_id=?5 AND l.state='active' AND l.machine_id>=?2
AND (l.machine_id,s.harness,s.scope_key)>(?2,?3,?4)
AND (s.owner_person_id IS NULL OR s.owner_person_id=?6)
ORDER BY l.machine_id,s.harness,s.scope_key LIMIT ?7
