//! Read and validate one stored notice window and its cadence alignment.
//!
//! Every read names one window or one recipient, so a damaged window is only
//! ever seen by the work that concerns its own recipient (O2).
use central_storage::{Statement, StoreFailure};
use fleet_runtime_ports::{
    CentralStore, guarded_statements::text, stored_values::string, workspace_decode_error::corrupt,
};
use fleet_workspace_access::read_notice_cadence;
use workspace_ids::NotificationWindowId;
use workspace_model::{ActorIdentityId, Timestamp};

#[derive(Clone)]
pub(crate) struct NotificationWindow {
    pub id: NotificationWindowId,
    pub recipient: ActorIdentityId,
    pub first: Timestamp,
    pub due: Timestamp,
}
pub(crate) fn parse<T: std::str::FromStr>(value: &str, field: &str) -> Result<T, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}
pub(crate) fn parse_time(value: &str, field: &str) -> Result<Timestamp, StoreFailure> {
    let time: Timestamp = parse(value, field)?;
    if !central_engine_model::supported_time(time) {
        return Err(corrupt(field));
    }
    Ok(time)
}

/// The one window with this id, validated against its recipient's cadence.
pub(crate) async fn read_notification_window(
    host: &impl CentralStore,
    window: &NotificationWindowId,
) -> Result<Option<NotificationWindow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT window_id,recipient_actor,first_activity_at,due_at FROM mail_notification_windows WHERE window_id=?",
            args: vec![text(window)],
        })
        .await?;
    let row = match rows.rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(corrupt("mail_notification_windows.window_id")),
    };
    let first = parse_time(
        string(&rows, row, "first_activity_at")?,
        "mail_notification_windows.first_activity_at",
    )?;
    let due = parse_time(
        string(&rows, row, "due_at")?,
        "mail_notification_windows.due_at",
    )?;
    if !central_engine_model::on_five_minute_grid(due) {
        return Err(corrupt("mail_notification_windows.due_at"));
    }
    let recipient = parse(
        string(&rows, row, "recipient_actor")?,
        "mail_notification_windows.recipient_actor",
    )?;
    let cadence = read_notice_cadence(host, &recipient).await?;
    if due.timestamp().rem_euclid(i64::from(cadence.seconds())) != 0 {
        return Err(corrupt("mail_notification_windows.due_at"));
    }
    let id = parse(
        string(&rows, row, "window_id")?,
        "mail_notification_windows.window_id",
    )?;
    if &id != window {
        return Err(corrupt("mail_notification_windows.window_id"));
    }
    Ok(Some(NotificationWindow {
        id,
        recipient,
        first,
        due,
    }))
}

/// The id of the recipient's open window. Only the id is decoded, so a window
/// whose other columns are damaged is still retimed by its own recipient.
pub(crate) async fn recipient_window_id(
    host: &impl CentralStore,
    recipient: &ActorIdentityId,
) -> Result<Option<NotificationWindowId>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?",
            args: vec![text(recipient)],
        })
        .await?;
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(parse(
            string(&rows, row, "window_id")?,
            "mail_notification_windows.window_id",
        )?)),
        _ => Err(corrupt("mail_notification_windows.recipient_actor")),
    }
}
