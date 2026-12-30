#[path = "due_drain.rs"]
mod due_drain;
#[path = "due_drain_machine.rs"]
mod due_drain_machine;
#[path = "due_drain_transitions.rs"]
mod due_drain_transitions;
use super::engine_host_binding::{EngineHost, FleetEngine};
use central_engine_model::{
    DueBatchPolicy, DueEntry, DueListKind, DueRow, EngineTime, InstanceKey, MachineKind,
    RetirementThreshold,
};
use central_storage::{
    AlarmPublication, AlarmUpdate, BatchOutcome, EngineAlarmPlan, StatementBatch, StoreFailure,
};
pub use due_drain::{AfterReply, AlarmOwner, Answer, DueDrain, FiredAlarm};
use due_drain_machine::{DueDrainEvent, PassPermit};
use fleet_contracts::{AlarmNotPublished, AlarmResult, EngineSubject};
use fleet_runtime_ports::{CentralStore, workspace_decode_error::corrupt};
use futures_util::{StreamExt, stream};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "due_batch_execution_test.rs"]
mod tests;

/// Only the pass runner can lend this authority to the units it dispatches.
///
/// ```compile_fail
/// let forged = fleet_engine::RunningPass::new(chrono::DateTime::UNIX_EPOCH);
/// ```
pub struct RunningPass {
    started: EngineTime,
    progressed: AtomicBool,
    more_due: AtomicBool,
    waiting: std::sync::Mutex<Vec<fleet_runtime::BusyTurn>>,
    central_lane: futures_util::lock::Mutex<()>,
}

impl RunningPass {
    fn new(started: EngineTime) -> Self {
        Self {
            started,
            progressed: AtomicBool::new(false),
            more_due: AtomicBool::new(false),
            waiting: Default::default(),
            central_lane: Default::default(),
        }
    }
    /// When this pass looked for due work. A rest that a unit leaves is due since then: it never
    /// looks like new work to the closing check, so the four passes stay the most of one wake.
    #[must_use]
    pub fn started(&self) -> EngineTime {
        self.started
    }
    /// Units of this pass take Central's turn one after another, so none finds it busy
    /// because of a sibling.
    pub async fn central_lane(&self) -> futures_util::lock::MutexGuard<'_, ()> {
        self.central_lane.lock().await
    }
    /// For a turn held from outside the lane, by a request or by a schedule start. A schedule
    /// start takes Central's turn without the lane on both hosts, so every pass that starts one
    /// can set a unit aside. The unit stays due: another pass, the next event or the alarm runs it.
    pub fn set_aside(&self, release: fleet_runtime::BusyTurn) {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(release);
    }
    fn busy(self) -> Vec<fleet_runtime::BusyTurn> {
        self.waiting
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn made_progress(&self) {
        self.progressed.store(true, Ordering::Release);
    }
    /// A unit finished one page and its next page is due at once, so another pass follows.
    pub fn next_page_is_due(&self) {
        self.more_due.store(true, Ordering::Release);
    }
}

pub enum DueCutoff {
    BatchStart,
    LookAheadHorizon,
}
/// How one kind's due rows run within a batch.
#[derive(Clone, Copy)]
pub enum TimedRowOrder {
    /// Each named row runs as its own unit. An unreadable row fails its own
    /// attempt. A row without a readable subject is skipped.
    Concurrent(OrderedRowControl),
    /// The kind's rows run one after another as a single unit, each under its
    /// own attempt record, so rows that share a turn never skip each other. An
    /// unreadable row fails its own record and the rest still run.
    OneAtATime(OrderedRowControl),
}
/// The attempt record each row of a timed kind runs under.
#[derive(Clone, Copy)]
pub struct OrderedRowControl {
    pub attempt_subject: fn(InstanceKey) -> EngineSubject,
    pub retirement_threshold: RetirementThreshold,
}
pub struct TimedSourceSchedule {
    pub machine_kind: MachineKind,
    pub due_cutoff_policy: DueCutoff,
    pub row_order: TimedRowOrder,
}
pub enum DueDiscoveryError {
    InvalidBounds(central_engine_model::DueQueryError),
    ReadFailed(StoreFailure),
}

pub enum TimedRowOutcome {
    Handled { work: AlarmResult, progressed: bool },
    CentralStoreFailed,
}
pub trait TimedDueDispatch<Host: EngineHost>: Send + Sync {
    type TimedSourceKind: Copy + Send + Sync + 'static;
    fn ordered_timed_source_kinds(&self) -> &'static [Self::TimedSourceKind];
    fn timed_source_schedule(&self, kind: Self::TimedSourceKind) -> TimedSourceSchedule;
    fn discover_due_entries(
        &self,
        host: &Host,
        kind: Self::TimedSourceKind,
        cutoff: EngineTime,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<DueEntry>, DueDiscoveryError>> + Send;
    fn dispatch_timed_due_row(
        &self,
        engine: &FleetEngine<'_, Host>,
        pass: &RunningPass,
        host: &Host,
        kind: Self::TimedSourceKind,
        row: DueRow,
    ) -> impl Future<Output = TimedRowOutcome> + Send;
}
pub struct WholeDueUnitControl {
    pub attempt_subject: EngineSubject,
    pub retirement_threshold: RetirementThreshold,
}
pub enum WholeUnitOutcome {
    Skipped,
    Completed(AlarmResult),
}

enum DueBatchUnit<TimedKind, WholeKind> {
    TimedMachineRow(
        TimedKind,
        #[cfg_attr(
            not(any(feature = "test-support", test)),
            expect(
                dead_code,
                reason = "only tests and visit receipts inspect the source kind"
            )
        )]
        MachineKind,
        DueRow,
    ),
    UnreadableTimedRow(
        #[cfg_attr(
            not(any(feature = "test-support", test)),
            expect(
                dead_code,
                reason = "only tests and visit receipts inspect the source kind"
            )
        )]
        MachineKind,
        OrderedRowControl,
        InstanceKey,
        central_storage::CorruptReason,
    ),
    /// Each row's start is recorded when that row runs.
    TimedMachineRowsInOrder(TimedKind, MachineKind, OrderedRowControl, Vec<DueEntry>),
    Whole(WholeKind, WholeDueUnitControl),
}
#[cfg(feature = "test-support")]
impl<TimedKind, WholeKind> DueBatchUnit<TimedKind, WholeKind> {
    fn build_due_unit_start_receipt(&self, now: EngineTime) -> Option<fleet_runtime::DueUnitStart> {
        let (kind, key) = match self {
            Self::TimedMachineRow(_, kind, row) => (kind.0, row.key.0.clone()),
            Self::UnreadableTimedRow(kind, _, key, _) => (kind.0, key.0.clone()),
            Self::TimedMachineRowsInOrder(..) => return None,
            Self::Whole(_, unit) => (
                unit.attempt_subject.kind.0,
                unit.attempt_subject.key.0.clone(),
            ),
        };
        Some(fleet_runtime::DueUnitStart {
            batch_start_unix_millis: now.timestamp_millis(),
            machine_kind: kind.to_owned(),
            subject_key: key,
        })
    }
}

fn timed_source_units<TimedKind: Copy, WholeKind>(
    kind: TimedKind,
    machine_kind: MachineKind,
    row_order: TimedRowOrder,
    entries: Vec<DueEntry>,
) -> Vec<DueBatchUnit<TimedKind, WholeKind>> {
    match row_order {
        TimedRowOrder::Concurrent(control) => entries
            .into_iter()
            .filter_map(|entry| match entry {
                DueEntry::Due(row) => Some(DueBatchUnit::TimedMachineRow(kind, machine_kind, row)),
                DueEntry::Unreadable { key, reason } => Some(DueBatchUnit::UnreadableTimedRow(
                    machine_kind,
                    control,
                    key,
                    reason,
                )),
                DueEntry::UnreadableSubject { .. } => None,
            })
            .collect(),
        TimedRowOrder::OneAtATime(_) if entries.is_empty() => Vec::new(),
        TimedRowOrder::OneAtATime(control) => vec![DueBatchUnit::TimedMachineRowsInOrder(
            kind,
            machine_kind,
            control,
            entries,
        )],
    }
}

/// A due-work source can be held independently of its individual rows.
pub enum SourceDiscovery<T> {
    Discovered(T),
    Skipped,
    StoreDown(StoreFailure),
}

pub fn timed_source_attempt_subject(kind: MachineKind) -> EngineSubject {
    EngineSubject {
        kind: MachineKind("engine_source"),
        key: InstanceKey(kind.0.into()),
    }
}
/// The kind's due rows; any unreadable row fails the whole read.
pub async fn read_due_rows(
    host: &impl CentralStore,
    kind: DueListKind,
    cutoff: EngineTime,
    limit: usize,
) -> Result<Vec<DueRow>, DueDiscoveryError> {
    central_engine_model::readable_due_rows(read_due_entries(host, kind, cutoff, limit).await?)
        .map_err(|reason| DueDiscoveryError::ReadFailed(StoreFailure::Corrupt { reason }))
}

/// The kind's due entries, an unreadable row naming its subject kept as its own entry.
pub async fn read_due_entries(
    host: &impl CentralStore,
    kind: DueListKind,
    cutoff: EngineTime,
    limit: usize,
) -> Result<Vec<DueEntry>, DueDiscoveryError> {
    let query = central_engine_model::due_list_query(kind, cutoff, limit)
        .map_err(DueDiscoveryError::InvalidBounds)?;
    host.read_timed_due_entries(query)
        .await
        .map_err(DueDiscoveryError::ReadFailed)
}

impl<Host: EngineHost> FleetEngine<'_, Host> {
    pub async fn publish_engine_alarm(
        &self,
        plan: EngineAlarmPlan,
    ) -> Result<AlarmPublication, AlarmNotPublished> {
        match self
            .central_store()
            .run_batch(StatementBatch {
                statements: vec![],
                alarm: AlarmUpdate::Engine(plan),
            })
            .await
        {
            Ok(BatchOutcome::Applied { publication, .. }) => match publication {
                AlarmPublication::Set { .. } | AlarmPublication::Cleared => Ok(publication),
                AlarmPublication::Failed { reason } => Err(AlarmNotPublished {
                    failure: StoreFailure::AlarmUnpublishable { reason },
                }),
                AlarmPublication::Unchanged => Err(AlarmNotPublished {
                    failure: corrupt("engine.alarm_publication"),
                }),
            },
            Ok(
                BatchOutcome::GuardFailed { .. }
                | BatchOutcome::ConstraintViolated { .. }
                | BatchOutcome::StatementRejected { .. },
            ) => Err(AlarmNotPublished {
                failure: corrupt("engine.alarm_batch"),
            }),
            Err(failure) => Err(AlarmNotPublished { failure }),
        }
    }

    async fn run_due_batch(
        &self,
        now: EngineTime,
        horizon: EngineTime,
        pass: &RunningPass,
        permit: PassPermit,
    ) -> (AlarmResult, DueDrainEvent) {
        let _scope = self.0.due_batch_scope();
        let policy = DueBatchPolicy::DEFAULT;
        #[cfg(feature = "test-support")]
        self.due_batch_state()
            .record_batch_start(now.timestamp_millis());
        let mut units = Vec::new();
        let mut more_timed_rows_due = false;
        let mut central_down = false;
        let mut progress = false;
        let timed_due_dispatch = self.0.timed_due_dispatch();
        for &kind in timed_due_dispatch.ordered_timed_source_kinds() {
            let timed_source_schedule = timed_due_dispatch.timed_source_schedule(kind);
            let subject = timed_source_attempt_subject(timed_source_schedule.machine_kind);
            let cutoff = match timed_source_schedule.due_cutoff_policy {
                DueCutoff::BatchStart => now,
                DueCutoff::LookAheadHorizon => horizon,
            };
            let machine_kind = timed_source_schedule.machine_kind;
            let discover = async {
                let mut entries = timed_due_dispatch
                    .discover_due_entries(self.0, kind, cutoff, policy.per_kind_cap + 1)
                    .await?;
                let has_more = entries.len() > policy.per_kind_cap;
                entries.truncate(policy.per_kind_cap);
                // Both orders charge unreadable rows to their subjects during
                // dispatch. Only discovery failures belong to the source.
                Ok((
                    has_more,
                    timed_source_units(
                        kind,
                        machine_kind,
                        timed_source_schedule.row_order,
                        entries,
                    ),
                ))
            };
            match self
                .run_source_controlled_discovery(&subject, discover)
                .await
            {
                SourceDiscovery::Discovered((has_more, kind_units)) => {
                    more_timed_rows_due |= has_more;
                    units.extend(kind_units);
                }
                SourceDiscovery::Skipped => continue,
                SourceDiscovery::StoreDown(_) => {
                    central_down = true;
                    break;
                }
            }
        }
        let mut due_work_result = AlarmResult::default();
        if !central_down {
            units.extend(
                self.0
                    .ordered_whole_units()
                    .iter()
                    .map(|&kind| DueBatchUnit::Whole(kind, self.0.whole_unit(kind))),
            );
            let stop_after_store_failure = AtomicBool::new(false);
            let mut completed = stream::iter(units)
                .map(|unit| {
                    let stop_after_store_failure = &stop_after_store_failure;
                    async move {
                        if stop_after_store_failure.load(Ordering::Acquire) {
                            return (AlarmResult::default(), false);
                        }
                        #[cfg(feature = "test-support")]
                        if let Some(start) = unit.build_due_unit_start_receipt(now) {
                            self.due_batch_state().record_unit_start(start);
                        }
                        let (due_work_result, progressed, central_store_failed) =
                            self.dispatch_due_batch_unit(unit, now, pass).await;
                        if central_store_failed {
                            stop_after_store_failure.store(true, Ordering::Release);
                        }
                        (due_work_result, progressed)
                    }
                })
                .buffer_unordered(8);
            while let Some((done, advanced)) = completed.next().await {
                due_work_result += done;
                progress |= advanced;
            }
            central_down = stop_after_store_failure.load(Ordering::Acquire);
        }
        let event = match (
            central_down,
            more_timed_rows_due || pass.more_due.load(Ordering::Acquire),
            progress || pass.progressed.load(Ordering::Acquire),
        ) {
            (true, _, _) => DueDrainEvent::DrainFaulted(permit.wake_id),
            (false, false, _) => DueDrainEvent::ShortPassFinished(permit.wake_id),
            (false, true, true) => DueDrainEvent::FullPassMadeProgress(permit.wake_id),
            (false, true, false) => DueDrainEvent::FullPassMadeNoProgress(permit.wake_id),
        };
        (due_work_result, event)
    }

    async fn dispatch_due_batch_unit(
        &self,
        unit: DueBatchUnit<
            <Host::TimedDueDispatch as TimedDueDispatch<Host>>::TimedSourceKind,
            Host::WholeUnitKind,
        >,
        now: EngineTime,
        pass: &RunningPass,
    ) -> (AlarmResult, bool, bool) {
        match unit {
            DueBatchUnit::TimedMachineRow(kind, _, row) => {
                match self
                    .0
                    .timed_due_dispatch()
                    .dispatch_timed_due_row(self, pass, self.0, kind, row)
                    .await
                {
                    TimedRowOutcome::Handled { work, progressed } => (work, progressed, false),
                    TimedRowOutcome::CentralStoreFailed => (AlarmResult::default(), false, true),
                }
            }
            DueBatchUnit::UnreadableTimedRow(_, control, key, reason) => (
                AlarmResult::default(),
                false,
                self.fail_unreadable_subject(
                    &(control.attempt_subject)(key),
                    control.retirement_threshold,
                    reason,
                )
                .await,
            ),
            DueBatchUnit::TimedMachineRowsInOrder(kind, machine_kind, control, entries) => {
                self.dispatch_rows_in_order(kind, machine_kind, control, entries, now, pass)
                    .await
            }
            DueBatchUnit::Whole(kind, unit) => {
                let (work, down) = self
                    .run_whole_unit_with_attempt_control(kind, unit, now)
                    .await;
                (work, false, down)
            }
        }
    }

    async fn run_whole_unit_with_attempt_control(
        &self,
        kind: Host::WholeUnitKind,
        unit: WholeDueUnitControl,
        now: EngineTime,
    ) -> (AlarmResult, bool) {
        let WholeDueUnitControl {
            attempt_subject: subject,
            retirement_threshold: threshold,
        } = unit;
        let host = self.0;
        self.run_attempt_controlled_unit(&subject, threshold, async |observed| {
            host.run_whole_unit(kind, now, &subject, observed).await
        })
        .await
    }
}
