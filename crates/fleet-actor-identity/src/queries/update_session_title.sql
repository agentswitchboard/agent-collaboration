UPDATE actor_machine_sessions SET title=?, title_seq=?, working_folder=COALESCE(?,working_folder), summary=COALESCE(?,summary), updated_at=?
WHERE central_session_id=? AND current_machine_id=? AND current_enrollment_id=? AND attachment_generation=? AND session_state='active' AND title_seq<?
