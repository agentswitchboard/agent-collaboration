SELECT approved_by_person_id
FROM login_machine_approvals
WHERE approval_id = ?1 AND machine_id = ?2 AND state = 'enrolled'
