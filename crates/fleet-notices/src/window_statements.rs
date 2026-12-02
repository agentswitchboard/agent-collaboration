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

/// The windows a cancellation empties: those of the cancelled recipient (or of
/// anyone, when the thread was resolved) holding at least one of the thread's
/// items and nothing else. Binds `?1` workspace, `?2` thread, `?3` recipient.
macro_rules! windows_emptied_by_cancellation {
    () => {
        "SELECT w.window_id FROM mail_notification_windows w WHERE (?3 IS NULL OR w.recipient_actor=?3) AND EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=w.window_id AND i.workspace_id=?1 AND i.thread_id IS ?2) AND NOT EXISTS(SELECT 1 FROM mail_notification_window_items j WHERE j.window_id=w.window_id AND NOT (j.workspace_id=?1 AND j.thread_id IS ?2))"
    };
}

/// Cancel one thread's notice items, for one recipient or, when the thread was
/// resolved, for all, and remove each window this empties with its due entry and
/// attempt record, so no `notice_window` subject outlives its window. Windows the
/// cancellation does not touch are left as they are, an empty damaged window and
/// its failure record included (O2).
pub(crate) fn cancellation_statements(
    workspace: &WorkspaceId,
    thread: &ThreadId,
    recipient: Option<&workspace_model::ActorIdentityId>,
) -> Vec<GuardedStatement> {
    let recipient = || recipient.map_or(SqlValue::Null, text);
    let emptied = || {
        vec![
            text(workspace),
            text(thread),
            recipient(),
            text(DueKind::NoticeWindow.tag()),
        ]
    };
    vec![
        // The due entries and records of the windows about to be emptied go first,
        // while their items still say which windows those are.
        any(
            concat!(
                "DELETE FROM engine_due_entries WHERE work_kind=?4 AND entry_role='item' AND subject_key IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            emptied(),
        ),
        any(
            concat!(
                "DELETE FROM engine_work_attempts WHERE machine_kind=?4 AND subject_key IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            emptied(),
        ),
        any(
            "DELETE FROM mail_notification_window_items WHERE workspace_id=? AND thread_id=? AND (? IS NULL OR window_id IN (SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?))",
            vec![text(workspace), text(thread), recipient(), recipient()],
        ),
        // Every window keeps a due entry while it has items, so an emptied window
        // is one this cancellation just left without items and without its entry.
        any(
            "DELETE FROM mail_notification_windows WHERE (?1 IS NULL OR recipient_actor=?1) AND NOT EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=mail_notification_windows.window_id) AND NOT EXISTS(SELECT 1 FROM engine_due_entries d WHERE d.work_kind=?2 AND d.entry_role='item' AND d.subject_key=mail_notification_windows.window_id)",
            vec![recipient(), text(DueKind::NoticeWindow.tag())],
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
