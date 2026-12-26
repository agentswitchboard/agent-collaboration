//! Fold workspace changes into window updates and queued-notice edits.
use crate::{
    NoticeCancellation, NoticeMailbox,
    notice_recipients::targeted_recipients,
    recipient_cadence::notice_due_with_cadence,
    window_rows::NotificationWindow,
    window_statements::{cancellation_statements, window_statements},
};
use central_storage::StoreFailure;
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_workspace_access::{
    WorkspaceAccess, read_notice_cadence, workspace_row_codec::WorkspaceRows,
};
use workspace_model as m;
use workspace_model::{NoticeCadence, Timestamp, WorkspaceId};

/// Ordered notice statements and counts for a workspace drain. Under the same
/// central turn used for planning, append the drain's cursor compare-and-set
/// after these statements and apply them together in one alarm-updating batch.
pub struct WorkspaceNoticePlan {
    pub statements: fleet_engine::DueWritePlan,
    pub window_items_added: usize,
    pub skipped_recipients: usize,
    pub unresolved_recipients: usize,
    pub unreadable_recipients: usize,
    pub expired_changes: usize,
}

/// The caller holds the central turn and supplies the mailbox for this execution.
/// Append the cursor compare-and-set after the returned statements and commit
/// them together with the alarm update while still holding that turn.
pub async fn plan_workspace_notices_held<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    mailbox: &impl NoticeMailbox,
    workspace: &WorkspaceId,
    rows: &WorkspaceRows,
    now: Timestamp,
    expired_through: Timestamp,
) -> Result<WorkspaceNoticePlan, StoreFailure> {
    let mut cancellations = Vec::new();
    // Windows this drain may open, one per recipient. A recipient's existing
    // window is never read here: its items attach by recipient, so a damaged
    // window cannot stop this drain for anyone (O2).
    let mut windows: Vec<NotificationWindow> = Vec::new();
    let mut plan = WorkspaceNoticePlan {
        statements: fleet_engine::DueWritePlan::default(),
        window_items_added: 0,
        skipped_recipients: 0,
        unresolved_recipients: 0,
        unreadable_recipients: 0,
        expired_changes: 0,
    };
    let mut changes: Vec<_> = rows.changes.iter().collect();
    changes.sort_by_key(|change| change.position);
    for change in changes {
        let event = change.change()?.event;
        if let Some(thread) = &change.thread_id {
            let member = match &event {
                m::ChangeEvent::Left { member } | m::ChangeEvent::NotificationsOff { member } => {
                    Some(member)
                }
                _ => None,
            };
            if member.is_some() || matches!(event, m::ChangeEvent::Resolved) {
                cancellations.push(NoticeCancellation {
                    thread: thread.clone(),
                    recipient: member.cloned(),
                });
                plan.statements
                    .extend(cancellation_statements(workspace, thread, member));
                continue;
            }
        }
        // Cancellations still retract queued mail regardless of age.
        let first = change
            .created_at
            .ok_or_else(|| corrupt("workspace_changes.created_at"))?;
        // On 18 November 2026 the owner allowed notices to be dropped after 24 hours,
        // so changes that old get no notice and the posts stay on the board.
        if first <= expired_through {
            plan.expired_changes += 1;
            continue;
        }
        let mut recipients = targeted_recipients(change, rows)?;
        if let Some(thread) = &change.thread_id {
            let current = rows
                .threads
                .iter()
                .find(|row| &row.thread_id == thread)
                .ok_or_else(|| corrupt("workspace_changes.thread_id"))?;
            if current.state == m::ThreadState::Resolved {
                continue;
            }
            recipients.extend(
                rows.members
                    .iter()
                    .filter(|member| {
                        &member.thread_id == thread
                            && member.state == m::MembershipState::Joined
                            && member.notifications == m::NotificationSetting::On
                            && member.actor_identity_id != change.actor
                    })
                    .map(|member| member.actor_identity_id.clone()),
            );
        }
        for recipient in recipients {
            let existing = windows.iter().find(|window| window.recipient == recipient);
            // Only recipient reads can be skipped. Minting, planning and committing
            // the page remain all-or-nothing.
            let window = match recipient_admission(
                execution, mailbox, workspace, change, &recipient, existing,
            )
            .await
            {
                Ok(RecipientAdmission::JoinsWindow(window)) => window,
                Ok(RecipientAdmission::OpensWindow(cadence)) => {
                    let window = NotificationWindow {
                        id: execution.mint()?,
                        recipient: recipient.clone(),
                        first,
                        due: notice_due_with_cadence(now, cadence)?,
                    };
                    windows.push(window.clone());
                    window
                }
                Ok(RecipientAdmission::Ineligible) => {
                    plan.skipped_recipients += 1;
                    continue;
                }
                Ok(RecipientAdmission::Unresolved) => {
                    plan.unresolved_recipients += 1;
                    continue;
                }
                Err(StoreFailure::Corrupt { .. }) => {
                    plan.unreadable_recipients += 1;
                    continue;
                }
                Err(failure) => return Err(failure),
            };
            plan.statements.append(window_statements(
                &window,
                workspace,
                change.thread_id.as_ref(),
                &change.change_id,
                execution.mint()?,
                now,
            )?);
            plan.window_items_added += 1;
        }
    }
    plan.statements.extend(
        mailbox
            .plan_cancel_queued_notices_held(workspace, &cancellations, now)
            .await?,
    );
    Ok(plan)
}

enum RecipientAdmission {
    JoinsWindow(NotificationWindow),
    OpensWindow(NoticeCadence),
    Ineligible,
    Unresolved,
}

async fn recipient_admission<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    mailbox: &impl NoticeMailbox,
    workspace: &WorkspaceId,
    change: &fleet_workspace_access::workspace_change_records::StoredChange,
    recipient: &m::ActorIdentityId,
    existing: Option<&NotificationWindow>,
) -> Result<RecipientAdmission, StoreFailure> {
    let target = match WorkspaceAccess::new(execution)
        .read_actor_identity(recipient)
        .await?
    {
        Some(m::Identity::AgentSession { session }) => session,
        Some(m::Identity::Person { .. }) => return Ok(RecipientAdmission::Ineligible),
        None => return Ok(RecipientAdmission::Unresolved),
    };
    if !mailbox
        .admit_notice_recipient_held(workspace, &target, change.thread_id.as_ref(), &change.item)
        .await?
    {
        return Ok(RecipientAdmission::Ineligible);
    }
    Ok(match existing {
        Some(window) => RecipientAdmission::JoinsWindow(window.clone()),
        None => RecipientAdmission::OpensWindow(
            read_notice_cadence(execution.statement_host(), recipient).await?,
        ),
    })
}
