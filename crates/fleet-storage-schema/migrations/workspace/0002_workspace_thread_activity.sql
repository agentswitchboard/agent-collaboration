-- Denormalized thread activity counters/timestamps for indexed newest-activity-first
-- Board thread pagination without correlated workspace_posts scans (D166, D167).
ALTER TABLE workspace_threads ADD COLUMN last_activity_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_threads ADD COLUMN post_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_threads ADD COLUMN last_post_at TEXT;
ALTER TABLE workspace_threads ADD COLUMN last_post_preview TEXT;

UPDATE workspace_threads
SET
    post_count = (SELECT COUNT(*) FROM workspace_posts p WHERE p.thread_id = workspace_threads.thread_id),
    last_post_at = (SELECT p.created_at FROM workspace_posts p WHERE p.thread_id = workspace_threads.thread_id ORDER BY p.post_id DESC LIMIT 1),
    last_post_preview = (SELECT substr(p.body, 1, 280) FROM workspace_posts p WHERE p.thread_id = workspace_threads.thread_id ORDER BY p.post_id DESC LIMIT 1),
    last_activity_at_ms = COALESCE(
        (SELECT CAST(round(unixepoch(p.created_at, 'subsec') * 1000) AS INTEGER)
         FROM workspace_posts p WHERE p.thread_id = workspace_threads.thread_id ORDER BY p.post_id DESC LIMIT 1),
        CAST(round(unixepoch(created_at, 'subsec') * 1000) AS INTEGER)
    );

CREATE INDEX threads_by_activity ON workspace_threads(last_activity_at_ms DESC, thread_id DESC);
