-- A caller's own writes are read on every board read (`pending_for`, oldest first) and every
-- outgoing-status read (`outgoing_for`). Both select by the caller; `pending_for` also orders
-- by creation. Without this index each read scans the whole retained outbox.
CREATE INDEX outbox_items_by_caller ON outbox_items (caller_json, created_at, request_id);
