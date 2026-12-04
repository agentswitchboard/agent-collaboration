DELETE FROM approval_requests
WHERE approval_row_id = ?1 AND origin_kind = 'machine_session'
