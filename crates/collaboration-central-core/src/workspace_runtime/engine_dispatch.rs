//! Core's concrete timed jobs and whole-unit execution.
use super::mcp_dispatch::{McpDueKind, mcp_operation_subject, mcp_tool_approval_subject};
use crate::WorkspaceRuntime;
use crate::s4a_wake_composition::{S4aDueKind, s4a_delivery_subject, s4a_wake_subject};
use crate::s4b_schedule_composition::{S4bDueKind, s4b_run_subject, s4b_schedule_subject};
use central_engine_model::{
    DueEntry, DueRow, EngineTime, InstanceKey, MachineKind, RetirementThreshold,
};
use fleet_contracts::{AlarmResult, EngineSubject, LegacyUnitOutcome, ObservedControl};
use fleet_engine::{
    DueCutoff, DueDiscoveryError, FleetEngine, OrderedRowControl, TimedDueDispatch, TimedRowOrder,
    TimedRowOutcome, TimedSourceSchedule, WholeDueUnitControl, WholeUnitOutcome,
};
use fleet_mail::{
    DirectMark, ExpireAt, SystemMessageExpiry, SystemMessageExpiryStore, insert_message,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_schedules::{self as automation_timer, AutomationStore};

#[derive(Clone, Copy)]
pub enum DueKind {
    Wake,
    Automation,
    DirectMessage,
    SystemMessageExpiry,
    ApprovalRequestExpiry,
    NoticeWindow,
    S4aWake,
    S4aWakeDelivery,
    S4bSchedule,
    S4bScheduleRun,
    McpToolApproval,
    McpOperation,
    #[cfg(feature = "test-support")]
    Probe,
}
impl DueKind {
    fn kind(self) -> MachineKind {
        match self {
            Self::Wake => MachineKind("wake_timer"),
            Self::Automation => MachineKind("automation_timer"),
            Self::DirectMessage => MachineKind("direct_message"),
            Self::ApprovalRequestExpiry => MachineKind("approval_request"),
            Self::SystemMessageExpiry => {
                <SystemMessageExpiry as central_engine_model::Machine>::KIND
            }
            Self::NoticeWindow => fleet_notices::NOTICE_WINDOW_KIND,
            Self::S4aWake => S4aDueKind::Wake.machine_kind(),
            Self::S4aWakeDelivery => S4aDueKind::Delivery.machine_kind(),
            Self::S4bSchedule => S4bDueKind::Schedule.machine_kind(),
            Self::S4bScheduleRun => S4bDueKind::Run.machine_kind(),
            Self::McpToolApproval => McpDueKind::ToolApproval.machine_kind(),
            Self::McpOperation => McpDueKind::Operation.machine_kind(),
            #[cfg(feature = "test-support")]
            Self::Probe => MachineKind("engine_probe"),
        }
    }
}

pub struct CoreTimedRows;
impl<H: CentralStore, S: WorkspaceStores> TimedDueDispatch<WorkspaceRuntime<H, S>>
    for CoreTimedRows
{
    type TimedSourceKind = DueKind;
    fn ordered_timed_source_kinds(&self) -> &'static [DueKind] {
        &[
            DueKind::Wake,
            DueKind::Automation,
            DueKind::DirectMessage,
            // An offer expires before its delivery's retry or its wake's next occurrence in the
            // same batch, so each S4a row reads the settled offer.
            DueKind::SystemMessageExpiry,
            DueKind::S4aWake,
            DueKind::S4aWakeDelivery,
            DueKind::S4bScheduleRun,
            DueKind::S4bSchedule,
            DueKind::ApprovalRequestExpiry,
            DueKind::NoticeWindow,
            // An approval past its deadline closes its pending operation
            // before that batch's armed deadlines settle.
            DueKind::McpToolApproval,
            DueKind::McpOperation,
            #[cfg(feature = "test-support")]
            DueKind::Probe,
        ]
    }
    fn timed_source_schedule(&self, kind: DueKind) -> TimedSourceSchedule {
        TimedSourceSchedule {
            machine_kind: kind.kind(),
            due_cutoff_policy: if matches!(
                kind,
                DueKind::DirectMessage
                    | DueKind::SystemMessageExpiry
                    | DueKind::ApprovalRequestExpiry
                    | DueKind::NoticeWindow
                    | DueKind::S4aWake
                    | DueKind::S4aWakeDelivery
                    | DueKind::S4bSchedule
                    | DueKind::S4bScheduleRun
                    | DueKind::McpToolApproval
                    | DueKind::McpOperation
            ) {
                DueCutoff::BatchStart
            } else {
                DueCutoff::LookAheadHorizon
            },
            // Windows share the central turn they fire under; in one batch they
            // fire one after another instead of skipping each other, each under
            // its own `notice_window` record, an unreadable one included. S4a
            // wakes and deliveries likewise each fail alone, so a row whose due
            // entry cannot be read is charged to its own subject, never its source.
            row_order: match kind {
                DueKind::NoticeWindow => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: fleet_notices::notice_window_subject,
                    retirement_threshold: fleet_notices::NOTICE_WINDOW_RETIREMENT,
                }),
                DueKind::S4aWake => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: s4a_wake_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::S4aWakeDelivery => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: s4a_delivery_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::S4bSchedule => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: s4b_schedule_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::S4bScheduleRun => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: s4b_run_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::McpToolApproval => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: mcp_tool_approval_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::McpOperation => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: mcp_operation_subject,
                    retirement_threshold: RetirementThreshold::DEFAULT,
                }),
                DueKind::Wake
                | DueKind::Automation
                | DueKind::DirectMessage
                | DueKind::SystemMessageExpiry
                | DueKind::ApprovalRequestExpiry => TimedRowOrder::Concurrent,
                #[cfg(feature = "test-support")]
                DueKind::Probe => TimedRowOrder::Concurrent,
            },
        }
    }
    async fn discover_due_entries(
        &self,
        runtime: &WorkspaceRuntime<H, S>,
        kind: DueKind,
        cutoff: EngineTime,
        limit: usize,
    ) -> Result<Vec<DueEntry>, DueDiscoveryError> {
        let store = runtime.execution.statement_host();
        // Notice windows and S4a rows each fail alone, so their lists keep
        // unreadable rows; every other kind's rows share its source record.
        let rows = match kind {
            DueKind::NoticeWindow => {
                return fleet_notices::due_notice_windows(store, cutoff, limit).await;
            }
            DueKind::ApprovalRequestExpiry => {
                let cutoff = approval_due_cutoff(store, runtime.execution.organization(), cutoff)
                    .await
                    .map_err(DueDiscoveryError::ReadFailed)?;
                fleet_engine::read_due_rows(
                    store,
                    central_engine_model::DueListKind::ApprovalExpiries,
                    cutoff,
                    limit,
                )
                .await
            }
            DueKind::Wake => fleet_wakes::due_wakes(store, cutoff, limit).await,
            DueKind::Automation => fleet_schedules::due_schedules(store, cutoff, limit).await,
            DueKind::DirectMessage => fleet_mail::due_direct_messages(store, cutoff, limit).await,
            DueKind::SystemMessageExpiry => {
                fleet_mail::due_system_message_expiries(store, cutoff, limit).await
            }
            DueKind::S4bSchedule => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::S4bSchedules,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::S4bScheduleRun => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::S4bScheduleRuns,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::S4aWake => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::S4aWakes,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::S4aWakeDelivery => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::S4aWakeDeliveries,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::McpToolApproval => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::McpToolApprovals,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::McpOperation => {
                return fleet_engine::read_due_entries(
                    store,
                    central_engine_model::DueListKind::McpOperations,
                    cutoff,
                    limit,
                )
                .await;
            }
            #[cfg(feature = "test-support")]
            DueKind::Probe => {
                fleet_engine::read_due_rows(
                    store,
                    central_engine_model::DueListKind::Probes,
                    cutoff,
                    limit,
                )
                .await
            }
        }?;
        Ok(rows.into_iter().map(DueEntry::Due).collect())
    }

    async fn dispatch_timed_due_row(
        &self,
        engine: &FleetEngine<'_, WorkspaceRuntime<H, S>>,
        runtime: &WorkspaceRuntime<H, S>,
        kind: DueKind,
        row: DueRow,
    ) -> TimedRowOutcome {
        let mut work = AlarmResult::default();
        let (done, down) = match kind {
            #[cfg(feature = "test-support")]
            DueKind::Probe => {
                engine
                    .run_due_machine_instance::<crate::engine_probe::EngineProbe, _>(
                        &crate::engine::probe_store::ProbeStore(runtime),
                        row,
                        "engine_probe_items.due_at",
                        |occurrence| crate::engine_probe::ProbeEvent::Due { occurrence },
                    )
                    .await
            }
            DueKind::Wake => runtime.dispatch_due_wake(engine, row).await,
            DueKind::NoticeWindow => {
                return runtime.dispatch_due_notice_window(engine, row).await;
            }
            DueKind::Automation => {
                engine
                    .run_due_machine_instance::<automation_timer::AutomationTimer, _>(
                        &AutomationStore::new(runtime, insert_message),
                        row,
                        "automation_schedules.next_due_at",
                        |occurrence| automation_timer::Event::Due { occurrence },
                    )
                    .await
            }
            DueKind::DirectMessage => {
                let subject = fleet_contracts::EngineSubject {
                    kind: central_engine_model::MachineKind("direct_message"),
                    key: row.key,
                };
                let (Ok(message_id), Some(occurrence), Ok(now)) = (
                    subject.key.0.parse(),
                    EngineTime::from_timestamp_millis(row.occurrence_ms),
                    runtime.execution.now(),
                ) else {
                    return TimedRowOutcome::CentralStoreFailed;
                };
                let store = &runtime.direct_messages;
                engine
                    .run_checked_due_machine_instance(
                        &subject,
                        store.apply_mark(DirectMark {
                            message_id,
                            occurrence,
                            now,
                            ids: runtime.execution.shared_ids(),
                        }),
                        |rejection, now| store.charge_rejected_mark(rejection, now),
                    )
                    .await
            }
            DueKind::ApprovalRequestExpiry => {
                let Some(dispatcher) = &runtime.link_call_dispatcher else {
                    return TimedRowOutcome::CentralStoreFailed;
                };
                let subject = fleet_contracts::EngineSubject {
                    kind: kind.kind(),
                    key: row.key.clone(),
                };
                let organization = runtime.execution.organization().clone();
                engine
                    .run_checked_due_machine_instance(
                        &subject,
                        async {
                            let applied = dispatcher
                                .apply_approval_deadline(organization, row)
                                .await?;
                            if let Some(completion) = applied.completion
                                && let Some(schedule) = &runtime.approval_delivery_completion
                            {
                                schedule(completion);
                            }
                            Ok(applied.outcome)
                        },
                        |impossible, _| async move { match impossible {} },
                    )
                    .await
            }
            DueKind::SystemMessageExpiry => {
                let message_key = row.key.0.clone();
                let expired = engine
                    .run_due_machine_instance::<SystemMessageExpiry, _>(
                        &SystemMessageExpiryStore::new(runtime),
                        row,
                        "mail_messages.delivery_window_ends_at",
                        ExpireAt,
                    )
                    .await;
                if expired.0 {
                    runtime.settle_expired_wake_offer(&message_key).await;
                }
                expired
            }
            DueKind::S4bSchedule => {
                runtime
                    .dispatch_due_s4b(engine, S4bDueKind::Schedule, row)
                    .await
            }
            DueKind::S4bScheduleRun => runtime.dispatch_due_s4b(engine, S4bDueKind::Run, row).await,
            DueKind::S4aWake => {
                runtime
                    .dispatch_due_s4a(engine, S4aDueKind::Wake, row)
                    .await
            }
            DueKind::S4aWakeDelivery => {
                runtime
                    .dispatch_due_s4a(engine, S4aDueKind::Delivery, row)
                    .await
            }
            DueKind::McpToolApproval => {
                runtime
                    .dispatch_due_mcp(engine, McpDueKind::ToolApproval, row)
                    .await
            }
            DueKind::McpOperation => {
                runtime
                    .dispatch_due_mcp(engine, McpDueKind::Operation, row)
                    .await
            }
        };
        match kind {
            // An S4a wake counts only when it fired an occurrence as a new delivery: a
            // collapsed tick or an end reached fires nothing.
            DueKind::Wake | DueKind::S4aWake => work.wakes_fired = usize::from(done),
            DueKind::Automation | DueKind::S4bSchedule => {
                work.automations_fired = usize::from(done)
            }
            // Cancels are observed through the messages they change.
            DueKind::DirectMessage
            | DueKind::SystemMessageExpiry
            | DueKind::ApprovalRequestExpiry
            | DueKind::NoticeWindow
            | DueKind::S4aWakeDelivery
            | DueKind::S4bScheduleRun
            | DueKind::McpToolApproval
            | DueKind::McpOperation => {}
            #[cfg(feature = "test-support")]
            DueKind::Probe => {}
        }

        if down {
            TimedRowOutcome::CentralStoreFailed
        } else {
            TimedRowOutcome::Handled(work)
        }
    }
}

#[derive(Clone, Copy)]
pub enum WholeKind {
    Drains,
}
impl WholeKind {
    pub(crate) fn description(self) -> WholeDueUnitControl {
        match self {
            Self::Drains => WholeDueUnitControl {
                attempt_subject: EngineSubject {
                    kind: MachineKind("legacy_workspace_drains"),
                    key: InstanceKey("all".into()),
                },
                retirement_threshold: RetirementThreshold::NOTICE_UNITS,
            },
        }
    }
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(crate) async fn execute_whole_unit(
        &self,
        kind: WholeKind,
        now: EngineTime,
        _subject: &EngineSubject,
        _observed: &ObservedControl,
    ) -> Result<WholeUnitOutcome, LegacyUnitOutcome> {
        let mut work = AlarmResult::default();
        match kind {
            WholeKind::Drains => {
                #[cfg(feature = "test-support")]
                self.execution
                    .count_legacy_invocation(|count| count.drains += 1);
                work.workspaces_drained = self.drain_due_workspaces(now).await?;
            }
        }
        Ok(WholeUnitOutcome::Completed(work))
    }

    /// One due window under its own `notice_window` attempt record (O2): its
    /// failure charges that window alone and the batch goes on to the next.
    async fn dispatch_due_notice_window(
        &self,
        engine: &FleetEngine<'_, Self>,
        row: DueRow,
    ) -> TimedRowOutcome {
        let Ok(now) = self.execution.now() else {
            return TimedRowOutcome::CentralStoreFailed;
        };
        let subject = fleet_notices::notice_window_subject(row.key.clone());
        let (work, central_down) = engine
            .run_attempt_controlled_unit(
                &subject,
                fleet_notices::NOTICE_WINDOW_RETIREMENT,
                async |_observed| self.fire_due_window(now, &row.key).await,
            )
            .await;
        if central_down {
            TimedRowOutcome::CentralStoreFailed
        } else {
            TimedRowOutcome::Handled(work)
        }
    }

    /// Fires one window under the central turn taken without waiting
    /// (change 7): a window another batch holds is skipped, not failed.
    async fn fire_due_window(
        &self,
        now: EngineTime,
        window: &InstanceKey,
    ) -> Result<WholeUnitOutcome, LegacyUnitOutcome> {
        let Some(_turn) = self.execution.try_central_turn() else {
            return Ok(WholeUnitOutcome::Skipped);
        };
        #[cfg(feature = "test-support")]
        self.execution
            .count_legacy_invocation(|count| count.windows += 1);
        let plan = fleet_notices::plan_due_window_held(
            &self.execution,
            &crate::notice_mailbox::NoticeMailbox(&self.execution),
            now,
            window,
        )
        .await?;
        let queues_notice = plan.queues_notice();
        // The kept notice tests hold the commit that delivers a window at the
        // existing timer-commit points; a window that queues nothing passes them by.
        #[cfg(feature = "test-support")]
        if queues_notice {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeTimerCommit)
                .await;
        }
        if let Some(delivery) = plan.apply_held().await? {
            (self.mail_delivery_ready)(delivery);
        }
        #[cfg(feature = "test-support")]
        if queues_notice {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::AfterTimerCommit)
                .await;
        }
        Ok(WholeUnitOutcome::Completed(AlarmResult {
            windows_fired: usize::from(queues_notice),
            ..AlarmResult::default()
        }))
    }
}

async fn approval_due_cutoff(
    store: &impl CentralStore,
    organization: &fleet_identity_protocol::OrganizationId,
    batch_start: EngineTime,
) -> Result<EngineTime, central_storage::StoreFailure> {
    let result = store
        .read(fleet_engine::approval_time_floor_statement(
            organization.as_str(),
        ))
        .await?;
    Ok(fleet_engine::decode_approval_time_floor(&result)?
        .map_or(batch_start, |observed| batch_start.max(observed)))
}
