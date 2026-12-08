-- The Router's session log, M3 (M18): one file for all sessions, written by one writer (D32).
-- Seven kinds of row: sessions and their histories; numbered events; items, messages and
-- turns with the agent's own ids beside them; the draft journal; approval waits; search
-- entries; and, in every event, room for the request that caused it (R50).
-- Clean start: this migration only ever applies to an empty store.
-- Times are UTC Unix milliseconds from the one injected clock.
-- Kinds, states and encodings are checked by Rust enums on write and on decode, not here.

-- Sessions. One row per session the Router keeps a log for.
CREATE TABLE session_headers (
    session_log_id TEXT PRIMARY KEY NOT NULL, -- The Router's UUIDv7 for this session's log.
    session_key TEXT NOT NULL UNIQUE, -- The Router's local session address.
    central_session_id TEXT, -- Central's portable UUIDv7, once registered.
    workspace_id TEXT, -- D43: bound by Central at registration; NULL is local-only.
    agent_kind TEXT, -- Which agent the session runs on.
    agent_session_id TEXT, -- The agent's own session id, as the agent gave it.
    current_history_id TEXT NOT NULL, -- The history new events are numbered in.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- Histories. A session's events are numbered within one history; a replaced history keeps
-- its events and numbers, and a position in it is answered "start again".
CREATE TABLE session_histories (
    history_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    session_log_id TEXT NOT NULL REFERENCES session_headers (session_log_id),
    newest_event_number INTEGER NOT NULL, -- 0 before the first event.
    next_item_place INTEGER NOT NULL, -- The next fixed place an item is given.
    start_may_be_missing INTEGER NOT NULL CHECK (start_may_be_missing IN (0, 1)),
    replaced INTEGER NOT NULL CHECK (replaced IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX session_histories_by_session ON session_histories (session_log_id);

-- Numbered events. Each is a fact never changed while the session is kept (R34).
CREATE TABLE session_events (
    event_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7, minted before the save so an uncertain
    -- commit is reconciled by looking for this exact event (R48).
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    event_number INTEGER NOT NULL, -- 1, 2, 3 ... within the history, no gap, no repeat.
    format_version INTEGER NOT NULL, -- R41.
    encoding TEXT NOT NULL, -- R41: how the body is encoded.
    request_id TEXT NOT NULL, -- R50: the causing command's request id; empty in M3.
    event_kind TEXT NOT NULL,
    item_id TEXT, -- The item this event is about, when it is about one.
    turn_id TEXT, -- The turn this event belongs to, when it belongs to one.
    body TEXT NOT NULL, -- The encoded payload.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, event_number)
);

-- Items, with the agent's ids beside the Router's. This is the readable view: one row per
-- item at its fixed place, pointing at the item's latest event, rebuildable from the log.
-- An assistant item's message is named by its group_id.
CREATE TABLE session_items (
    item_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    item_id TEXT NOT NULL, -- The Router's item id.
    turn_id TEXT,
    group_id TEXT, -- The assistant message (group) the item is drawn in.
    place INTEGER NOT NULL, -- The item's fixed place.
    item_state TEXT NOT NULL, -- Open, finished or interrupted.
    latest_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    agent_message_id TEXT, -- The agent's own message id, when it gave one.
    agent_tool_call_id TEXT, -- The agent's own tool-call id, when it gave one.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, item_id)
);
CREATE INDEX session_items_by_place ON session_items (history_id, place);

-- Turns, with the agent's turn id beside the Router's.
CREATE TABLE session_turns (
    turn_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    turn_id TEXT NOT NULL, -- The Router's turn id.
    turn_state TEXT NOT NULL, -- Open, ended or interrupted.
    started_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    closed_event_id TEXT REFERENCES session_events (event_id),
    agent_turn_id TEXT, -- The agent's own turn or input id, when it reported one.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, turn_id)
);

-- The draft journal: text in progress, never numbered, never searched (R46). One journal per
-- open part and attempt; rows have a contiguous ordinal and name the revision they extend.
CREATE TABLE session_drafts (
    draft_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    item_id TEXT NOT NULL,
    part_key TEXT NOT NULL, -- The open part within the item.
    attempt INTEGER NOT NULL, -- A replay or second attempt has a journal of its own.
    ordinal INTEGER NOT NULL, -- 1, 2, 3 ... within the journal; also the text revision.
    extends_revision INTEGER NOT NULL, -- The revision this row extends; 0 for the first.
    layout TEXT NOT NULL, -- Replace or append.
    encoding TEXT NOT NULL,
    byte_len INTEGER NOT NULL,
    text TEXT NOT NULL,
    captured_at INTEGER NOT NULL, -- When the writer took the text.
    created_at INTEGER NOT NULL, -- When it was saved.
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, item_id, part_key, attempt, ordinal)
);

-- Approval waits the session saw (R49): our private reference, turn, item and local state only.
-- Never the offer, the answer, the agent's callback, a secret or the list of who may answer.
CREATE TABLE approval_waits (
    wait_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    private_ref TEXT NOT NULL UNIQUE, -- Our private reference to the request.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    turn_id TEXT,
    item_id TEXT,
    router_run_id TEXT NOT NULL, -- The Router run that saw the wait.
    local_state TEXT NOT NULL, -- Open, closed or interrupted.
    opened_event_id TEXT NOT NULL REFERENCES session_events (event_id),
    closed_event_id TEXT REFERENCES session_events (event_id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX approval_waits_by_history ON approval_waits (history_id, local_state);

-- Search entries (R36): the latest confirmed revision of what the person typed, the agent's
-- replies and what each tool was asked to do. The words are in session_search_index.
CREATE TABLE session_search_entries (
    search_entry_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    index_rowid INTEGER NOT NULL UNIQUE, -- The entry's row in session_search_index.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    item_id TEXT NOT NULL,
    event_id TEXT NOT NULL REFERENCES session_events (event_id), -- The revision it came from.
    speaker TEXT NOT NULL, -- Whose words: the person's, the agent's, or a tool's request.
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, item_id)
);

-- The word index. An FTS5 virtual table cannot hold a key or timestamps; its rowid is the
-- stable link from session_search_entries.index_rowid, and both are written in one save.
CREATE VIRTUAL TABLE session_search_index USING fts5 (words);
