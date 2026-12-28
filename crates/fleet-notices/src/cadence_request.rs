//! Plan the actor and pending-window updates for a cadence request.
use crate::{
    recipient_cadence::notice_due_with_cadence, window_rows::recipient_window_id,
    window_statements::window_due_key,
};
use central_storage::StoreFailure;
use fleet_engine::{DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_runtime_ports::stored_values::format_utc_millis;
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
};
use workspace_model::{ActorIdentityId, NoticeCadence, Timestamp};

/// The caller holds the central turn and has admitted the requesting session.
/// Apply these statements in that request's batch with its retained answer
/// and alarm update.
pub async fn plan_notice_cadence_held(
    host: &impl CentralStore,
    actor: &ActorIdentityId,
    cadence: NoticeCadence,
    now: Timestamp,
) -> Result<fleet_engine::DueWritePlan, StoreFailure> {
    let mut statements =
        fleet_engine::DueWritePlan::from(vec![fleet_workspace_access::plan_notice_cadence(
            actor, cadence, now,
        )?]);
    // Recompute the pending deadline from now on the new epoch cadence; the
    // policy, the window's deadline and its due entry share this request's
    // ledger batch. Only this actor's own window is read.
    if let Some(window) = recipient_window_id(host, actor).await? {
        let due = notice_due_with_cadence(now, cadence)?;
        statements.push(exact(
            "UPDATE mail_notification_windows SET due_at=?,updated_at=? WHERE window_id=?",
            vec![
                text(format_utc_millis(due)),
                text(format_utc_millis(now)),
                text(&window),
            ],
        ));
        statements.append(plan_due_table_change(
            &DueTableChange::PublishItem(DueOwnerTiming::at(window_due_key(&window), due)?),
            now,
        )?);
    }
    // A cadence update also validates publication when there is no open window.
    statements.require_recompute();
    Ok(statements)
}
