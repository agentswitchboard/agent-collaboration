-- A session's display title, projected by the Router that holds it
-- (sessions/DEL-22, R57). 0001..0029 remain byte-identical.
--
-- title is NULL until the Router names one; when set it holds 1 to 1024 UTF-8
-- bytes, validated by Rust's SessionTitle on every write and read (AGENTS.md).
-- title_seq orders the Router's title updates within one attachment: an update
-- applies only with a title_seq greater than the stored one, so a delayed or
-- reordered older title never replaces a newer one. A registration's title is
-- stored at 0, and reattaching to another Router resets it to 0 in the same
-- statement that advances attachment_generation, so the new Router's first
-- update (1) applies while the old Router's updates fail the generation fence.
ALTER TABLE actor_machine_sessions ADD COLUMN title TEXT;
ALTER TABLE actor_machine_sessions ADD COLUMN title_seq INTEGER NOT NULL DEFAULT 0;
