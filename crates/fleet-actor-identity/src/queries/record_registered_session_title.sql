UPDATE actor_machine_sessions SET title=?, working_folder=?, summary=?, updated_at=?
WHERE central_session_id=? AND title IS NULL AND title_seq=0 AND attachment_generation=1 AND session_state='active'
