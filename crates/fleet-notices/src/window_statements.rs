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
        // Every statement that names the windows this cancellation empties runs
        // while their items still say which windows those are, so no other window
        // (an empty damaged one included) is ever touched. The emptied windows go
        // before their items, so `defer_foreign_keys = ON` defers the items'
        // reference check to COMMIT: SQLite then checks every reference, refuses
        // the commit if any item still names a missing window, and switches the
        // deferral back off on commit or rollback. It is never switched off here,
        // because doing so inside the transaction discards the counted violations
        // unchecked. On a Durable Object the batch is a savepoint inside the
        // object's implicit transaction, so the deferral stays on for the rest of
        // that transaction and every deferred reference is enforced at its commit;
        // it is never cleared part way through.
        any("PRAGMA defer_foreign_keys = ON", vec![]),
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
            concat!(
                "DELETE FROM mail_notification_windows WHERE window_id IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            vec![text(workspace), text(thread), recipient()],
        ),
        // The recipient filter reads only window ids, which items keep after their
        // window row went in the statement before.
        any(
            "DELETE FROM mail_notification_window_items WHERE workspace_id=? AND thread_id=? AND (? IS NULL OR window_id IN (SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?) OR window_id NOT IN (SELECT window_id FROM mail_notification_windows))",
            vec![text(workspace), text(thread), recipient(), recipient()],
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
