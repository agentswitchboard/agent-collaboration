//! Core's timed jobs, ordered by source and isolated by subject.
use super::mcp_dispatch::{McpDueKind, mcp_operation_subject, mcp_tool_approval_subject};
use super::reply_due_candidate::approval_due_cutoff;
use crate::WorkspaceRuntime;
use crate::s4a_wake_composition::{S4aDueKind, s4a_delivery_subject, s4a_wake_subject};
use crate::s4b_schedule_composition::{S4bDueKind, s4b_run_subject, s4b_schedule_subject};
use central_engine_model::{
    DueEntry, DueListKind, DueRow, EngineTime, InstanceKey, MachineKind, RetirementThreshold,
};
use fleet_contracts::{AlarmResult, EngineSubject, LegacyUnitOutcome};
use fleet_engine::{
    DueCutoff, DueDiscoveryError, FleetEngine, OrderedRowControl, TimedDueDispatch, TimedRowOrder,
    TimedRowOutcome, TimedSourceSchedule, WholeUnitOutcome,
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
    WorkspaceDrain,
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
            Self::WorkspaceDrain => MachineKind(DueListKind::WorkspaceDrains.machine_kind()),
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

fn automation_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: DueKind::Automation.kind(),
        key,
    }
}

fn direct_message_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: DueKind::DirectMessage.kind(),
        key,
    }
}

fn system_message_expiry_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: DueKind::SystemMessageExpiry.kind(),
        key,
    }
}

fn approval_request_expiry_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: DueKind::ApprovalRequestExpiry.kind(),
        key,
    }
}

#[cfg(feature = "test-support")]
fn probe_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: DueKind::Probe.kind(),
        key,
    }
}

fn concurrent_rows(attempt_subject: fn(InstanceKey) -> EngineSubject) -> TimedRowOrder {
    TimedRowOrder::Concurrent(OrderedRowControl {
        attempt_subject,
        retirement_threshold: RetirementThreshold::DEFAULT,
    })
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
            DueKind::WorkspaceDrain,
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
                    | DueKind::WorkspaceDrain
            ) {
                DueCutoff::BatchStart
            } else {
                DueCutoff::LookAheadHorizon
            },
            // Rows that share a turn must run in sequence. Both orders use
            // the row's own attempt record when its due time is unreadable.
            row_order: match kind {
                DueKind::WorkspaceDrain => TimedRowOrder::OneAtATime(OrderedRowControl {
                    attempt_subject: WorkspaceRuntime::<H, S>::workspace_drain_subject,
                    retirement_threshold: RetirementThreshold::NOTICE_UNITS,
                }),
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
                DueKind::Wake => concurrent_rows(WorkspaceRuntime::<H, S>::wake_attempt_subject),
                DueKind::Automation => concurrent_rows(automation_subject),
                DueKind::DirectMessage => concurrent_rows(direct_message_subject),
                DueKind::SystemMessageExpiry => concurrent_rows(system_message_expiry_subject),
                DueKind::ApprovalRequestExpiry => concurrent_rows(approval_request_expiry_subject),
                #[cfg(feature = "test-support")]
                DueKind::Probe => concurrent_rows(probe_subject),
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
        // Keep unreadable entries intact so dispatch can isolate each named subject.
        let list = match kind {
            DueKind::NoticeWindow => {
                return fleet_notices::due_notice_windows(store, cutoff, limit).await;
            }
            DueKind::ApprovalRequestExpiry => {
                let cutoff = approval_due_cutoff(store, runtime.execution.organization(), cutoff)
                    .await
                    .map_err(DueDiscoveryError::ReadFailed)?;
                return fleet_engine::read_due_entries(
                    store,
                    DueListKind::ApprovalExpiries,
                    cutoff,
                    limit,
                )
                .await;
            }
            DueKind::WorkspaceDrain => DueListKind::WorkspaceDrains,
            DueKind::Wake => DueListKind::Wakes,
            DueKind::Automation => DueListKind::Schedules,
            DueKind::DirectMessage => DueListKind::DirectMessages,
            DueKind::SystemMessageExpiry => DueListKind::SystemExpiries,
            DueKind::S4bSchedule => DueListKind::S4bSchedules,
            DueKind::S4bScheduleRun => DueListKind::S4bScheduleRuns,
            DueKind::S4aWake => DueListKind::S4aWakes,
            DueKind::S4aWakeDelivery => DueListKind::S4aWakeDeliveries,
            DueKind::McpToolApproval => DueListKind::McpToolApprovals,
            DueKind::McpOperation => DueListKind::McpOperations,
            #[cfg(feature = "test-support")]
            DueKind::Probe => DueListKind::Probes,
        };
        fleet_engine::read_due_entries(store, list, cutoff, limit).await
    }

    async fn dispatch_timed_due_row(
        &self,
        engine: &FleetEngine<'_, WorkspaceRuntime<H, S>>,
        pass: &fleet_engine::RunningPass,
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
            DueKind::WorkspaceDrain => {
                return runtime
                    .dispatch_due_workspace_drain(engine, row, pass)
                    .await;
            }
            DueKind::Wake => runtime.dispatch_due_wake(engine, row).await,
            DueKind::NoticeWindow => {
                return runtime.dispatch_due_notice_window(engine, row, pass).await;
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
                let subject = direct_message_subject(row.key);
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
                let subject = approval_request_expiry_subject(row.key.clone());
                let organization = runtime.execution.organization().clone();
                engine
                    .run_checked_due_machine_instance(
                        &subject,
                        async {
                            let applied = dispatcher
                                .apply_approval_deadline(organization, row, pass)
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
            | DueKind::McpOperation
            | DueKind::WorkspaceDrain => {}
            #[cfg(feature = "test-support")]
            DueKind::Probe => {}
        }

        if down {
            TimedRowOutcome::CentralStoreFailed
        } else {
            TimedRowOutcome::Handled {
                work,
                progressed: done,
            }
        }
    }
}

#[derive(Clone, Copy)]
pub enum WholeKind {}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    async fn dispatch_due_workspace_drain(
        &self,
        engine: &FleetEngine<'_, Self>,
        row: DueRow,
        pass: &fleet_engine::RunningPass,
    ) -> TimedRowOutcome {
        let subject = Self::workspace_drain_subject(row.key);
        let Ok(workspace) = subject.key.0.parse::<workspace_model::WorkspaceId>() else {
            let failed = engine
                .fail_unreadable_subject(
                    &subject,
                    RetirementThreshold::NOTICE_UNITS,
                    central_storage::CorruptReason::BadValue {
                        column: "mail_workspace_drains.workspace_id".into(),
                    },
                )
                .await;
            return if failed {
                TimedRowOutcome::CentralStoreFailed
            } else {
                TimedRowOutcome::Handled {
                    work: AlarmResult::default(),
                    progressed: false,
                }
            };
        };
        let _turn = match self.execution.workspace_turns().take_or_watch(&workspace) {
            Ok(guard) => guard,
            Err(release) => {
                pass.set_aside(release);
                return TimedRowOutcome::Handled {
                    work: AlarmResult::default(),
                    progressed: false,
                };
            }
        };
        if !matches!(self.alarm_organization_is_provisioned().await, Ok(true)) {
            return TimedRowOutcome::CentralStoreFailed;
        }
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_engine(
                fleet_runtime::PausePoint::AfterEngineLoad,
                workspace.as_str(),
            )
            .await;
        let (work, down) = engine
            .run_attempt_controlled_unit(&subject, RetirementThreshold::NOTICE_UNITS, async |_| {
                #[cfg(feature = "test-support")]
                self.execution
                    .count_legacy_invocation(|count| count.drains += 1);
                let Some(ran) = self
                    .drain_one_due_workspace(&workspace, pass)
                    .await
                    .map_err(|error| error.in_workspace(&workspace))?
                else {
                    return Ok(WholeUnitOutcome::Skipped);
                };
                Ok(WholeUnitOutcome::Completed(AlarmResult {
                    workspaces_drained: usize::from(ran),
                    ..AlarmResult::default()
                }))
            })
            .await;
        if down {
            TimedRowOutcome::CentralStoreFailed
        } else {
            TimedRowOutcome::Handled {
                work,
                progressed: work.workspaces_drained > 0,
            }
        }
    }

    /// One due window under its own `notice_window` attempt record (O2): its
    /// failure charges that window alone and the batch goes on to the next.
    async fn dispatch_due_notice_window(
        &self,
        engine: &FleetEngine<'_, Self>,
        row: DueRow,
        pass: &fleet_engine::RunningPass,
    ) -> TimedRowOutcome {
        let _lane = pass.central_lane().await;
        let _turn = match self.execution.take_or_watch_central_turn() {
            Ok(guard) => guard,
            Err(release) => {
                pass.set_aside(release);
                return TimedRowOutcome::Handled {
                    work: AlarmResult::default(),
                    progressed: false,
                };
            }
        };
        if !matches!(self.alarm_organization_is_provisioned().await, Ok(true)) {
            return TimedRowOutcome::CentralStoreFailed;
        }
        let Ok(now) = self.execution.now() else {
            return TimedRowOutcome::CentralStoreFailed;
        };
        let subject = fleet_notices::notice_window_subject(row.key.clone());
        let (work, central_down) = engine
            .run_attempt_controlled_unit(
                &subject,
                fleet_notices::NOTICE_WINDOW_RETIREMENT,
                async |_observed| {
                    self.fire_due_window(now, &row.key, engine.running_pass())
                        .await
                },
            )
            .await;
        if central_down {
            TimedRowOutcome::CentralStoreFailed
        } else {
            TimedRowOutcome::Handled {
                work,
                progressed: work.windows_fired > 0,
            }
        }
    }

    /// Fires one window under the central turn taken without waiting
    /// (change 7): a window another batch holds is skipped, not failed.
    async fn fire_due_window(
        &self,
        now: EngineTime,
        window: &InstanceKey,
        pass: Option<&fleet_engine::RunningPass>,
    ) -> Result<WholeUnitOutcome, LegacyUnitOutcome> {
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
        if let Some(delivery) = plan.apply_held(pass).await? {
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
