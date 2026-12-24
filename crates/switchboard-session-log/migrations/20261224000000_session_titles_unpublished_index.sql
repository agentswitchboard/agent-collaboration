-- The titles Central's list does not match yet (R75), for the retried publish. The predicate is
-- the one `SessionLogStore::unpublished_titles` filters by, so that read visits owed titles only,
-- however many settled titles the log keeps.
CREATE INDEX IF NOT EXISTS idx_session_titles_unpublished
    ON session_titles (title_row_id)
    WHERE central_published_event_number IS NULL
       OR central_published_event_number != title_event_number;
