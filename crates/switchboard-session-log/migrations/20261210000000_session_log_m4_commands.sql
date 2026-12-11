-- The session log, M4 (M19, M21): commands. A command's receipts are numbered events in
-- session_events (D33, R80). The tables below are indexes over those events, kept in the same
-- file and changed in the same forced save as the event that changes them (R71), and
-- rebuildable from the events alone; the body store keeps the full bodies of large user
-- messages (R78). Clean start: this migration only ever applies to an empty store.
-- Kinds and states are checked by Rust enums on write and on decode, not here.

-- A command's events, found by its request id, so a repeat gets the saved answer (R60).
CREATE INDEX session_events_by_request ON session_events (history_id, request_id);

-- Each command's newest standing, by request id, within its session (R60, R62).
CREATE TABLE session_command_receipts (
    receipt_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    request_id TEXT NOT NULL, -- The sender's UUIDv7 for the command.
    sender_person_id TEXT NOT NULL, -- The person Central admitted, never a name in the request.
    content_sha256 TEXT, -- The admitted content's digest; NULL for a retired request id,
    -- which names no content.
    receipt_state TEXT NOT NULL, -- The newest receipt event's state.
    receipt_event_id TEXT NOT NULL REFERENCES session_events (event_id), -- The first receipt.
    latest_event_id TEXT NOT NULL REFERENCES session_events (event_id), -- The newest receipt.
    turn_id TEXT, -- The turn the command named or started, once known.
    refusal_code TEXT, -- Why it was refused, when it was.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (session_log_id, request_id)
);

-- The waiting list (R66, R72): one row per prompt waiting to run, in FIFO order.
CREATE TABLE session_waiting_prompts (
    waiting_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    request_id TEXT NOT NULL,
    queue_order INTEGER NOT NULL, -- Counter, from 1, within the session.
    entry_version INTEGER NOT NULL, -- Counter, from 1; every change bumps it (R67).
    paused INTEGER NOT NULL CHECK (paused IN (0, 1)),
    queued_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (session_log_id, request_id)
);
CREATE INDEX session_waiting_prompts_by_order ON session_waiting_prompts (session_log_id, queue_order);

-- Each sender's prompt order within a session (R69).
CREATE TABLE session_sender_order (
    sender_order_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    sender_person_id TEXT NOT NULL,
    last_sequence INTEGER NOT NULL, -- Counter: the last admitted prompt's sequence.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (session_log_id, sender_person_id)
);

-- The log's body store (R78): the full body of a large user message, flushed before the
-- receipt that names it and kept as long as the message. A released body keeps its row so
-- the earlier receipt's reference reads "released".
CREATE TABLE session_body_blobs (
    blob_id TEXT PRIMARY KEY NOT NULL, -- The Router's UUIDv7, named by the reference.
    session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    request_id TEXT NOT NULL, -- The command whose prompt it belongs to.
    sha256_hex TEXT NOT NULL,
    media_type TEXT NOT NULL,
    name TEXT NOT NULL,
    full_bytes INTEGER NOT NULL,
    is_text INTEGER NOT NULL CHECK (is_text IN (0, 1)),
    body BLOB, -- NULL once released.
    released INTEGER NOT NULL CHECK (released IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX session_body_blobs_by_request ON session_body_blobs (session_log_id, request_id);

-- The Router's own title for a session (R75): the title event is its one lasting owner; this
-- row says which title event is newest and which one Central's list last matched.
CREATE TABLE session_titles (
    title_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    session_log_id TEXT NOT NULL UNIQUE REFERENCES session_headers (session_log_id),
    title TEXT NOT NULL,
    title_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    title_event_number INTEGER NOT NULL, -- Counter: the newest title event's number.
    central_published_event_number INTEGER, -- Counter: the title event Central matched.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- Where a forked session came from (R76): Router-made ids, the parent and the cut.
CREATE TABLE session_fork_origins (
    fork_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    child_session_key TEXT NOT NULL UNIQUE, -- The new session's local address.
    parent_session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    parent_history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    cut_item_id TEXT, -- The user message it was cut at; NULL for the whole session.
    fork_request_id TEXT NOT NULL,
    forked_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
