//! Admin discard of a retired notice window.
//!
//! The finishing view reads only the window's id and version, so a window
//! whose notice cannot be built (damaged due time, recipient or items) can
//! still be dropped. Dropping it removes the window, its items, its due entry
//! and its attempt record in one batch; no other recipient's window is read.
use central_engine_model::{
    Context, EngineTime, EventTag, InstanceKey, ItemFailureClass, Machine, MachineKind, RefusalTag,
    RetirementThreshold, StateTag, Transition, TransitionError,
};
use central_storage::{GuardedStatement, ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_contracts::{AttemptGuard, EngineSubject, SubjectVersion};
use fleet_engine::{
    DiscardSubjectStatements, FailureRecord, SubjectLoadFailure, VersionedSubjectState,
    read_observed_subject_version,
};
use fleet_runtime_ports::{
    guarded_statements::{any, exact, text},
    stored_values::format_utc_millis,
    workspace_decode_error::corrupt,
};
use workspace_ids::NotificationWindowId;

pub struct NoticeWindowFinish;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WindowFinishState {
    Open { window: NotificationWindowId },
    Dropped,
}
impl StateTag for WindowFinishState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Open { .. } => "open",
            Self::Dropped => "dropped",
        }
    }
    fn is_terminal(&self) -> bool {
        match self {
            Self::Open { .. } => false,
            Self::Dropped => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowFinishEvent {
    Discard,
}
impl EventTag for WindowFinishEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Discard => "discard",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WindowFinishEffect {
    /// Remove the window's items and then the window itself.
    DropWindow(NotificationWindowId),
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum WindowFinishRefusal {
    AlreadyDropped,
}
impl RefusalTag for WindowFinishRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyDropped => "already_dropped",
        }
    }
}

impl Machine for NoticeWindowFinish {
    const KIND: MachineKind = crate::window_firing::NOTICE_WINDOW_KIND;
    type State = WindowFinishState;
    type Event = WindowFinishEvent;
    type Effect = WindowFinishEffect;
    type Error = WindowFinishRefusal;
    fn transition(
        state: &WindowFinishState,
        event: WindowFinishEvent,
        _context: &mut Context<'_>,
    ) -> Result<(WindowFinishState, Vec<WindowFinishEffect>), TransitionError<WindowFinishRefusal>>
    {
        match (state, event) {
            (WindowFinishState::Open { window }, WindowFinishEvent::Discard) => Ok((
                WindowFinishState::Dropped,
                vec![WindowFinishEffect::DropWindow(window.clone())],
            )),
            (WindowFinishState::Dropped, WindowFinishEvent::Discard) => {
                Err(TransitionError::Domain(WindowFinishRefusal::AlreadyDropped))
            }
        }
    }
    fn transitions() -> &'static [Transition] {
        &[Transition {
            from: "open",
            event: "discard",
            to: "dropped",
            terminal: true,
        }]
    }
    fn next_due(_state: &WindowFinishState) -> Option<EngineTime> {
        None
    }
    fn retirement_threshold() -> RetirementThreshold {
        crate::window_firing::NOTICE_WINDOW_RETIREMENT
    }
}

fn plan_window_version_read(key: &InstanceKey) -> Statement {
    Statement {
        sql: "SELECT window_id,updated_at FROM mail_notification_windows WHERE window_id=?",
        args: vec![text(&key.0)],
    }
}

fn decode_window_version(
    rows: &ReadOutcome,
) -> Result<
    Option<VersionedSubjectState<WindowFinishState, SubjectVersion>>,
    SubjectLoadFailure<SubjectVersion>,
> {
    let Some(version) = read_observed_subject_version(rows)? else {
        return Ok(None);
    };
    let window = match version.0.first() {
        Some(SqlValue::Text(id)) => id.parse().ok(),
        _ => None,
    };
    let Some(window) = window else {
        return Err(SubjectLoadFailure::CorruptSubjectRow {
            failure_class: ItemFailureClass::CorruptRow {
                column: "mail_notification_windows.window_id".into(),
                raw_value: None,
            },
            observed_subject_version: Box::new(version),
        });
    };
    Ok(Some(VersionedSubjectState {
        decoded_state: WindowFinishState::Open { window },
        observed_subject_version: version,
    }))
}

fn observed_cell(version: &SubjectVersion, index: usize) -> Result<SqlValue, StoreFailure> {
    version
        .0
        .get(index)
        .cloned()
        .ok_or_else(|| corrupt("mail_notification_windows.version"))
}

/// The version guard: the batch commits only while the window is unchanged.
fn plan_window_version_guard(
    prior: &VersionedSubjectState<WindowFinishState, SubjectVersion>,
    _next: &WindowFinishState,
    now: EngineTime,
) -> Result<GuardedStatement, StoreFailure> {
    let version = &prior.observed_subject_version;
    Ok(exact(
        "UPDATE mail_notification_windows SET updated_at=? WHERE window_id=? AND updated_at IS ?",
        vec![
            text(format_utc_millis(now)),
            observed_cell(version, 0)?,
            observed_cell(version, 1)?,
        ],
    ))
}

fn plan_window_drop(effect: &WindowFinishEffect) -> Result<Vec<GuardedStatement>, StoreFailure> {
    match effect {
        WindowFinishEffect::DropWindow(window) => Ok(vec![
            any(
                "DELETE FROM mail_notification_window_items WHERE window_id=?",
                vec![text(window)],
            ),
            exact(
                "DELETE FROM mail_notification_windows WHERE window_id=?",
                vec![text(window)],
            ),
        ]),
    }
}

macro_rules! window_attempt_arguments {
    ($($bind:ident = $value:expr),+ $(,)?) => {
        vec![$(fleet_engine::owner_sql::AttemptBind::into_storage($value)),+]
    };
}

/// A rejected discard charges the window's own record, guarded by the version
/// the discard observed.
fn plan_window_attempt(
    subject: &EngineSubject,
    record: &FailureRecord,
    prior: Option<&AttemptGuard>,
    version: &SubjectVersion,
) -> Result<GuardedStatement, StoreFailure> {
    let mut args = fleet_engine::engine_attempt_upsert_bindings!(
        window_attempt_arguments,
        subject,
        record,
        prior
    );
    args.push(observed_cell(version, 1)?);
    Ok(exact(
        fleet_engine::guarded_attempt_upsert_sql!(
            "EXISTS(SELECT 1 FROM mail_notification_windows WHERE window_id=?3 AND updated_at IS ?20)"
        ),
        args,
    ))
}

pub fn notice_window_finish_store() -> DiscardSubjectStatements<NoticeWindowFinish, SubjectVersion>
{
    DiscardSubjectStatements {
        plan_discard_subject_read: plan_window_version_read,
        decode_discard_subject: decode_window_version,
        plan_discard_subject_write: plan_window_version_guard,
        plan_discard_effect_writes: plan_window_drop,
        discard_attempt_failure_writer: plan_window_attempt,
    }
}

#[cfg(test)]
#[path = "window_finish_test.rs"]
mod tests;
