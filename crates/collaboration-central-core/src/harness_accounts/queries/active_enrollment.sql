SELECT a.approval_id,a.approved_by_person_id
FROM login_machines m JOIN login_machine_approvals a ON a.machine_id=m.machine_id AND a.state='enrolled' AND a.base_generation+1=m.enrollment_generation
WHERE m.machine_id=? AND m.state='enrolled'
