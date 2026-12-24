-- Answer bodies have a private reader. Keep their digest in the receipt.
-- Private rows carry the SHA-512 receipt digest in the existing text column.
ALTER TABLE session_body_blobs ADD COLUMN private_answer INTEGER NOT NULL DEFAULT 0 CHECK (private_answer IN (0,1));
CREATE INDEX session_receipts_by_state ON session_command_receipts (receipt_state,session_log_id);
CREATE INDEX session_events_by_item_cut ON session_events (history_id,item_id,event_number);
-- A replay must seek the request and read only its events in order.
CREATE INDEX session_events_request_order ON session_events (history_id,request_id,event_number);
ALTER TABLE session_command_receipts ADD COLUMN archive_request INTEGER NOT NULL DEFAULT 0 CHECK (archive_request IN (0,1));
CREATE UNIQUE INDEX completed_archive ON session_command_receipts(session_log_id) WHERE archive_request=1 AND receipt_state='ended';
