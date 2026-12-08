-- A draft row held within its part's item size limit (D22, R32, R46): whether its text was
-- cut, the full UTF-8 size of the text it stands for, and how many bytes of the kept text are
-- the true start (both present exactly when cut). The pairing is checked in Rust when a row
-- is read, never here.
ALTER TABLE session_drafts ADD COLUMN cut INTEGER NOT NULL DEFAULT 0 CHECK (cut IN (0, 1));
ALTER TABLE session_drafts ADD COLUMN full_byte_len INTEGER;
ALTER TABLE session_drafts ADD COLUMN cut_head_byte_len INTEGER;
