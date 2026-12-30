-- Older registrations have no projected folder or summary.
ALTER TABLE actor_machine_sessions ADD COLUMN working_folder TEXT;
ALTER TABLE actor_machine_sessions ADD COLUMN summary TEXT;
