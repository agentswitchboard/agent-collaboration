DROP INDEX messages_queued_by_machine;
DROP INDEX messages_queued_by_central_session;

CREATE INDEX mail_messages_queued_fixed_by_machine
    ON mail_messages (target_machine_id, created_at, message_id)
    WHERE state = 'queued' AND target_central_session_id IS NULL;

CREATE INDEX mail_messages_queued_by_central_session_created
    ON mail_messages (target_central_session_id, created_at, message_id)
    WHERE state = 'queued' AND target_central_session_id IS NOT NULL;

CREATE INDEX login_machine_approvals_completed_by_machine
    ON login_machine_approvals (machine_id, base_generation DESC)
    WHERE machine_client_id IS NOT NULL;
