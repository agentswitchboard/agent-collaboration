CREATE TABLE automation_instructions (
    instruction_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    creator_json TEXT NOT NULL,
    created_by_key TEXT NOT NULL,
    current_revision INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX automation_instructions_by_creator
    ON automation_instructions(created_by_key, instruction_id);

CREATE TABLE automation_instruction_revisions (
    revision_id TEXT PRIMARY KEY NOT NULL,
    instruction_id TEXT NOT NULL REFERENCES automation_instructions(instruction_id),
    revision INTEGER NOT NULL,
    body TEXT NOT NULL,
    author_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX automation_instruction_revisions_by_inst
    ON automation_instruction_revisions(instruction_id, revision);

ALTER TABLE automation_schedules ADD COLUMN catch_up_on_reconnect INTEGER NOT NULL DEFAULT 0 CHECK (catch_up_on_reconnect IN (0, 1));
ALTER TABLE automation_schedules ADD COLUMN instruction_template_id TEXT REFERENCES automation_instructions(instruction_id);
ALTER TABLE automation_schedules ADD COLUMN instruction_revision INTEGER;
ALTER TABLE automation_schedules ADD COLUMN run_session_mode TEXT NOT NULL DEFAULT 'existing_session';
ALTER TABLE automation_schedules ADD COLUMN fresh_launch_json TEXT;
UPDATE automation_schedules SET run_session_mode = 'own_thread'
WHERE schedule_kind = 's4b' AND ownership = 'ownThread';

ALTER TABLE automation_schedule_runs ADD COLUMN run_summary TEXT;
ALTER TABLE automation_schedule_runs ADD COLUMN run_session_id TEXT;

CREATE INDEX s4b_schedules_catch_up_by_target_machine
    ON automation_schedules(target_machine_id, automation_id)
    WHERE schedule_kind = 's4b' AND state = 'active' AND catch_up_on_reconnect = 1;
CREATE INDEX s4b_schedules_by_instruction ON automation_schedules(instruction_template_id, automation_id)
    WHERE instruction_template_id IS NOT NULL;
CREATE INDEX s4b_unended_runs_by_schedule ON automation_schedule_runs(schedule_id)
    WHERE state IN ('due','starting','retrying','running');

CREATE INDEX s4b_catch_up_by_anchor ON automation_schedules(target_central_session_id, automation_id)
    WHERE schedule_kind='s4b' AND state='active' AND catch_up_on_reconnect=1;

CREATE INDEX s4b_templates_by_creator ON automation_schedules(created_by_key,instruction_template_id);
CREATE INDEX s4b_templates_by_target ON automation_schedules(target_machine_id,target_session_id,instruction_template_id);
CREATE INDEX s4b_templates_by_anchor ON automation_schedules(target_central_session_id,instruction_template_id);
