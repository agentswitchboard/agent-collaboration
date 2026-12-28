CREATE INDEX session_receipts_by_state ON session_command_receipts (receipt_state,session_log_id);
ALTER TABLE session_command_receipts ADD COLUMN archive_request INTEGER NOT NULL DEFAULT 0 CHECK (archive_request IN (0,1));
CREATE UNIQUE INDEX completed_archive ON session_command_receipts(session_log_id) WHERE archive_request=1 AND receipt_state='ended';
