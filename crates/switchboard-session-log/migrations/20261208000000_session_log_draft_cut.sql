-- A draft row held within its part's item size limit (D22, R32, R46): whether its text was
-- cut, and the full UTF-8 size of the text it stands for (present exactly when cut). The
-- pairing of the two is checked in Rust when a row is read, never here.
ALTER TABLE session_drafts ADD COLUMN cut INTEGER NOT NULL DEFAULT 0 CHECK (cut IN (0, 1));
ALTER TABLE session_drafts ADD COLUMN full_byte_len INTEGER;
