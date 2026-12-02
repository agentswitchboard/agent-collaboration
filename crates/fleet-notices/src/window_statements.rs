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

pub(crate) fn delete_window_items_for_thread(
    workspace: &WorkspaceId,
    thread: &ThreadId,
    recipient: Option<&workspace_model::ActorIdentityId>,
) -> GuardedStatement {
    any(
        "DELETE FROM mail_notification_window_items WHERE workspace_id=? AND thread_id=? AND (? IS NULL OR window_id IN (SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?))",
        vec![
            text(workspace),
            text(thread),
            recipient.map_or(SqlValue::Null, text),
            recipient.map_or(SqlValue::Null, text),
        ],
    )
}

/// Remove every window left without items, with its due entry and attempt
/// record, so no `notice_window` subject outlives its window.
pub(crate) fn delete_empty_windows() -> Vec<GuardedStatement> {
    let kind = || text(DueKind::NoticeWindow.tag());
    vec![
        any(
            "DELETE FROM engine_due_entries WHERE work_kind=? AND entry_role='item' AND subject_key IN (SELECT w.window_id FROM mail_notification_windows w WHERE NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=w.window_id))",
            vec![kind()],
        ),
        any(
            "DELETE FROM engine_work_attempts WHERE machine_kind=? AND subject_key IN (SELECT w.window_id FROM mail_notification_windows w WHERE NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=w.window_id))",
            vec![kind()],
        ),
        any(
            "DELETE FROM mail_notification_windows WHERE NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=mail_notification_windows.window_id)",
            vec![],
        ),
    ]
}

/// Remove a fired or discarded window, its items, its due entry and any attempt
/// record for it, in that order.
pub(crate) fn delete_window(
    id: &NotificationWindowId,
    now: Timestamp,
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
    statements.extend(plan_due_table_change(
        &DueTableChange::RemoveItem(key.clone()),
        now,
    )?);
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
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let mut statements = vec![any(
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
    statements.extend(plan_due_table_change(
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
