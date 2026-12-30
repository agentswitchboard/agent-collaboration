//! Statements shared by the production writers and their SQLite plan checks.
pub(crate) const EDIT_SCHEDULE:&str="UPDATE automation_schedules SET text = ?1, run_timeout_seconds = ?2, state = ?3,
    next_due_at = ?4, evaluated_through_at = ?5, updated_at = ?6, timing_rule = ?14, anchor_at = ?15, expires_at = ?16, ends_at_json = ?17, instruction_template_id = ?21, instruction_revision = ?22
    WHERE automation_id = ?7 AND schedule_kind = 's4b' AND updated_at = ?8
    AND text = ?9 AND run_timeout_seconds = ?10 AND state = ?11
    AND next_due_at IS ?12 AND evaluated_through_at IS ?13 AND timing_rule = ?18 AND anchor_at = ?19 AND ends_at_json = ?20";

pub(crate) const CREATE_SCHEDULE:&str="INSERT INTO automation_schedules(
    automation_id, target, timing_rule, anchor_at, expires_at, evaluated_through_at,
    text, next_due_at, state, created_at, updated_at, schedule_kind, target_machine_id,
    target_session_id, target_central_session_id, ownership, run_timeout_seconds,
    created_by_json, created_by_key, ends_at_json, run_session_mode, catch_up_on_reconnect, fresh_launch_json, instruction_template_id, instruction_revision)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 's4b', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

pub(crate) const SETTLE_RUN: &str = "UPDATE automation_schedule_runs
    SET retry_count = ?, state = ?, state_json = ?,
    dispatched_machine_id = ?, dispatched_agent_session_id = ?,
    dispatched_enrollment_id = ?, dispatched_attachment_generation = ?,
    run_session_id = ?, run_summary = ?, updated_at = ?
    WHERE run_id = ? AND state_json = ? AND updated_at = ?";

pub(crate) const RECORD_RUN: &str = "INSERT INTO automation_schedule_runs(
    run_id, schedule_id, instruction_text, target_machine_id, target_session_id,
    target_central_session_id, dispatched_machine_id, dispatched_agent_session_id,
    dispatched_enrollment_id, dispatched_attachment_generation,
    effective_timeout_seconds, due_at, retry_count, state, state_json, created_at, updated_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

pub(crate) const CREATE_TEMPLATE: &str = "INSERT INTO automation_instructions(instruction_id,name,creator_json,created_by_key,current_revision,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6)";

pub(crate) const APPEND_REVISION: &str = "INSERT INTO automation_instruction_revisions(revision_id,instruction_id,revision,body,author_json,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6)";

pub(crate) const ADVANCE_TEMPLATE: &str = "UPDATE automation_instructions SET current_revision=?,updated_at=? WHERE instruction_id=? AND current_revision=?";
