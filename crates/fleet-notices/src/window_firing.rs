//! Plan and apply one due notice window as its own `notice_window` subject.
//!
//! Each window is read, validated and fired alone, so a damaged window charges
//! only its own attempt record and every other recipient's window still fires
//! in the same pass (O2).
use crate::{
    NoticeMailbox,
    notice_actor::route_notice_actor,
    window_items::window_notice_items,
    window_rows::read_notification_window,
    window_statements::{delete_window, window_due_key},
};
use central_engine_model::{EngineTime, InstanceKey, MachineKind, RetirementThreshold};
use central_storage::{AlarmUpdate, GuardedStatement, StatementBatch};
use fleet_contracts::{EngineSubject, LegacyUnitOutcome, MailDeliveryReady};
use fleet_engine::{DueTableChange, plan_due_table_change};
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_workspace_access::WorkspaceAccess;
use workspace_ids::NotificationWindowId;
use workspace_model::central_mail as mail;

pub const NOTICE_WINDOW_KIND: MachineKind = MachineKind("notice_window");

/// Owner decision: a notice window retires after 60 days of continuous failure.
pub const NOTICE_WINDOW_RETIREMENT: RetirementThreshold = RetirementThreshold::NOTICE_UNITS;

/// The attempt subject for one window.
pub fn notice_window_subject(window: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: NOTICE_WINDOW_KIND,
        key: window,
    }
}

pub struct DueWindowPlan<'store, Host: CentralStore> {
    store: &'store Host,
    statements: Vec<GuardedStatement>,
    delivery: Option<MailDeliveryReady>,
}

impl<Host: CentralStore> DueWindowPlan<'_, Host> {
    /// Whether applying this plan queues a notice.
    pub fn queues_notice(&self) -> bool {
        self.delivery.is_some()
    }

    /// Apply under the same central turn used for planning. Release the
    /// readiness hint only after the batch succeeds.
    pub async fn apply_held(self) -> Result<Option<MailDeliveryReady>, LegacyUnitOutcome> {
        if self.statements.is_empty() {
            return Ok(None);
        }
        LegacyUnitOutcome::batch(
            self.store
                .run_batch(StatementBatch {
                    statements: self.statements,
                    alarm: AlarmUpdate::Unchanged,
                })
                .await,
        )?;
        Ok(self.delivery)
    }
}

/// Plan one due window while holding the central turn, using a mailbox over the
/// same runtime. Apply a successful plan once under that same turn, or abandon
/// it without reporting the window fired.
///
/// The window, its cadence alignment, its items and its recipient are read for
/// this window only; any of them failing fails this window alone.
pub async fn plan_due_window_held<'store, Host: CentralStore, Stores: WorkspaceStores>(
    execution: &'store FleetRuntime<Host, Stores>,
    mailbox: &impl NoticeMailbox,
    now: EngineTime,
    window: &InstanceKey,
) -> Result<DueWindowPlan<'store, Host>, LegacyUnitOutcome> {
    let store = execution.statement_host();
    let id: NotificationWindowId = window
        .0
        .parse()
        .map_err(|_| corrupt("mail_notification_windows.window_id"))?;
    let mut plan = DueWindowPlan {
        store,
        statements: Vec::new(),
        delivery: None,
    };
    let Some(window) = read_notification_window(store, &id).await? else {
        // The window is gone; its due entry and attempt record go with it.
        let key = window_due_key(&id);
        plan.statements = plan_due_table_change(&DueTableChange::RemoveItem(key.clone()), now)?;
        plan.statements
            .push(fleet_engine::plan_due_item_attempt_clear(&key));
        return Ok(plan);
    };
    let items = window_notice_items(execution, &window.id).await?;
    if window.due > now {
        return Ok(plan);
    }
    let access = WorkspaceAccess::new(execution);
    if let Some(target) = route_notice_actor(&access, &window.recipient).await? {
        let mut admitted_items = Vec::with_capacity(items.len());
        for item in items {
            if mailbox
                .admit_notice_recipient_held(
                    &item.workspace_id,
                    &target,
                    item.thread_id.as_ref(),
                    &item.item,
                )
                .await?
            {
                admitted_items.push(item);
            }
        }
        if let Some(first) = admitted_items.first() {
            let source = mail::NoticeSource {
                change_id: first.change_id.clone(),
                recipient_actor: window.recipient.clone(),
                workspace_id: first.workspace_id.clone(),
                thread_id: first.thread_id.clone(),
            };
            let (planned, delivery) =
                mailbox.plan_sourced_notice(target, admitted_items, source, now)?;
            plan.statements.extend(planned);
            plan.delivery = Some(delivery);
        }
    }
    plan.statements.extend(delete_window(&window.id, now)?);
    Ok(plan)
}
