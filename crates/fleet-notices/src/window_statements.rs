//! Plan writes and removals of notice windows, their attached changes, and the
//! Engine due entry and attempt each window owns as a `notice_window` subject.
use crate::window_rows::NotificationWindow;
use central_engine_model::InstanceKey;
use central_storage::{GuardedStatement, SqlValue, StoreFailure};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_runtime_ports::guarded_statements::{any, exact, text};
use fleet_runtime_ports::stored_values::format_utc_millis;
use workspace_ids::{NotificationWindowId, NotificationWindowItemId};
use workspace_model::{ChangeId, ThreadId, Timestamp, WorkspaceId};

/// The Engine due entry that schedules this window.
pub(crate) fn window_due_key(window: &NotificationWindowId) -> DueItemKey {
    DueItemKey {
        kind: DueKind::NoticeWindow,
        subject: InstanceKey(window.to_string()),
    }
}

// The candidate window must have no item outside this workspace and thread.
// IS keeps an item with a NULL thread (for example, a role grant) in the window.
macro_rules! no_other_items {
    () => {
        "NOT EXISTS(SELECT 1 FROM mail_notification_window_items j WHERE j.window_id=w.window_id AND NOT (j.workspace_id=?1 AND j.thread_id IS ?2))"
    };
}

macro_rules! emptied_member_window {
    () => {
        concat!(
            "SELECT w.window_id FROM mail_notification_windows w WHERE w.recipient_actor=?3 ",
            "AND EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.workspace_id=?1 AND i.thread_id=?2 AND i.window_id=w.window_id) AND ",
            no_other_items!()
        )
    };
}

macro_rules! emptied_thread_windows {
    () => {
        concat!(
            "SELECT w.window_id FROM (SELECT DISTINCT window_id FROM mail_notification_window_items WHERE workspace_id=?1 AND thread_id=?2) w WHERE ",
            no_other_items!()
        )
    };
}

/// A member cancellation seeks one recipient. Resolution starts with the thread's items.
pub(crate) fn cancellation_statements(
    workspace: &WorkspaceId,
    thread: &ThreadId,
    recipient: Option<&workspace_model::ActorIdentityId>,
) -> Vec<GuardedStatement> {
    let kind = DueKind::NoticeWindow.tag();
    if let Some(actor) = recipient {
        let keys = || vec![text(workspace), text(thread), text(actor), text(kind)];
        return vec![
            any(
                concat!(
                    "DELETE FROM engine_due_entries WHERE work_kind=?4 AND entry_role='item' AND subject_key IN (",
                    emptied_member_window!(),
                    ")"
                ),
                keys(),
            ),
            any(
                concat!(
                    "DELETE FROM engine_work_attempts WHERE machine_kind=?4 AND subject_key IN (",
                    emptied_member_window!(),
                    ")"
                ),
                keys(),
            ),
            any(
                "DELETE FROM mail_notification_window_items WHERE workspace_id=?1 AND thread_id=?2 AND window_id=(SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?3)",
                vec![text(workspace), text(thread), text(actor)],
            ),
            // An administrator cannot discard a failure record once its window is gone.
            any(
                "DELETE FROM engine_work_attempts WHERE machine_kind=?2 AND subject_key=(SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?1 AND NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=mail_notification_windows.window_id) AND NOT EXISTS(SELECT 1 FROM engine_due_entries d WHERE d.work_kind=?2 AND d.entry_role='item' AND d.subject_key=mail_notification_windows.window_id))",
                vec![text(actor), text(kind)],
            ),
            // Keep damaged windows that can still fire (O2). An empty window
            // without a due entry would prevent this member opening a new one.
            any(
                "DELETE FROM mail_notification_windows WHERE recipient_actor=?1 AND NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=mail_notification_windows.window_id) AND NOT EXISTS(SELECT 1 FROM engine_due_entries d WHERE d.work_kind=?2 AND d.entry_role='item' AND d.subject_key=mail_notification_windows.window_id)",
                vec![text(actor), text(kind)],
            ),
        ];
    }

    // The items identify every window to remove, so delete them last and
    // leave SQLite to enforce their foreign keys at transaction commit.
    let keys = || vec![text(workspace), text(thread), text(kind)];
    vec![
        any("PRAGMA defer_foreign_keys = ON", vec![]),
        any(
            concat!(
                "DELETE FROM engine_due_entries WHERE work_kind=?3 AND entry_role='item' AND subject_key IN (",
                emptied_thread_windows!(),
                ")"
            ),
            keys(),
        ),
        any(
            concat!(
                "DELETE FROM engine_work_attempts WHERE machine_kind=?3 AND subject_key IN (",
                emptied_thread_windows!(),
                ")"
            ),
            keys(),
        ),
        any(
            concat!(
                "DELETE FROM mail_notification_windows WHERE window_id IN (",
                emptied_thread_windows!(),
                ")"
            ),
            vec![text(workspace), text(thread)],
        ),
        any(
            "DELETE FROM mail_notification_window_items WHERE workspace_id=?1 AND thread_id=?2",
            vec![text(workspace), text(thread)],
        ),
    ]
}

/// Remove a fired or discarded window, its items, its due entry and any attempt
/// record for it, in that order.
pub(crate) fn delete_window(
    id: &NotificationWindowId,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let key = window_due_key(id);
    let mut statements = vec![
        any(
            "DELETE FROM mail_notification_window_items WHERE window_id=?",
            vec![text(id)],
        ),
        exact(
            "DELETE FROM mail_notification_windows WHERE window_id=?",
            vec![text(id)],
        ),
    ];
    statements.push(fleet_engine::plan_due_item_removal(&key)?);
    statements.push(fleet_engine::plan_due_item_attempt_clear(&key));
    Ok(statements)
}

/// Open the recipient's window if none is open, publishing its due entry only
/// when this insert created it, then attach the change to whichever window is
/// open for that recipient.
pub(crate) fn window_statements(
    window: &NotificationWindow,
    workspace: &WorkspaceId,
    thread: Option<&ThreadId>,
    change: &ChangeId,
    item: NotificationWindowItemId,
    now: Timestamp,
) -> Result<fleet_engine::DueWritePlan, StoreFailure> {
    let statements = vec![any(
        "INSERT INTO mail_notification_windows(window_id,recipient_actor,first_activity_at,due_at,created_at,updated_at) VALUES (?,?,?,?,?,?) ON CONFLICT(recipient_actor) DO NOTHING",
        vec![
            text(&window.id),
            text(&window.recipient),
            text(format_utc_millis(window.first)),
            text(format_utc_millis(window.due)),
            text(format_utc_millis(now)),
            text(format_utc_millis(now)),
        ],
    )];
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::PublishInsertedItem(DueOwnerTiming::at(
            window_due_key(&window.id),
            window.due,
        )?),
        now,
    )?);
    statements.push(any(
        "INSERT INTO mail_notification_window_items(window_item_id,window_id,workspace_id,thread_id,change_id,created_at,updated_at) SELECT ?,window_id,?,?,?,?,? FROM mail_notification_windows WHERE recipient_actor=? ON CONFLICT(window_id,workspace_id,change_id) DO NOTHING",
        vec![
            text(item),
            text(workspace),
            thread.map_or(SqlValue::Null, text),
            text(change),
            text(format_utc_millis(now)),
            text(format_utc_millis(now)),
            text(&window.recipient),
        ],
    ));
    Ok(statements)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "window_statements_test.rs"]
mod tests;
