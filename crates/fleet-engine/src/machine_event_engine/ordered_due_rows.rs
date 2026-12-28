//! A kind's due rows run one after another, each under its own attempt record
//! (notices O2). A row whose due time cannot be read fails its own record through
//! the same gate as any other failure of that row, and the rows after it still run;
//! a row whose subject cannot be read is passed over without blocking the rest.
use super::due_batch_execution::{OrderedRowControl, TimedDueDispatch, TimedRowOutcome};
use super::engine_host_binding::{EngineHost, FleetEngine};
use central_engine_model::{DueEntry, EngineTime, InstanceKey, MachineKind, RetirementThreshold};
use central_storage::{CorruptReason, StoreFailure};
use fleet_contracts::{AlarmResult, EngineSubject, LegacyUnitOutcome};

impl<Host: EngineHost> FleetEngine<'_, Host> {
    /// Returns the work done and whether Central's store failed.
    pub(super) async fn dispatch_rows_in_order(
        &self,
        kind: <Host::TimedDueDispatch as TimedDueDispatch<Host>>::TimedSourceKind,
        machine_kind: MachineKind,
        control: OrderedRowControl,
        entries: Vec<DueEntry>,
        now: EngineTime,
        pass: &crate::RunningPass,
    ) -> (AlarmResult, bool, bool) {
        let mut progress = false;
        let mut work = AlarmResult::default();
        for entry in entries {
            match entry {
                DueEntry::Due(row) => {
                    self.record_ordered_row_start(now, machine_kind, &row.key);
                    match self
                        .0
                        .timed_due_dispatch()
                        .dispatch_timed_due_row(self, pass, self.0, kind, row)
                        .await
                    {
                        TimedRowOutcome::Handled {
                            work: done,
                            progressed,
                        } => {
                            work += done;
                            progress |= progressed;
                        }
                        TimedRowOutcome::CentralStoreFailed => return (work, progress, true),
                    }
                }
                DueEntry::Unreadable { key, reason } => {
                    self.record_ordered_row_start(now, machine_kind, &key);
                    if self.fail_unreadable_row(control, key, reason).await {
                        return (work, progress, true);
                    }
                }
                // Nothing names this row, so no record can be charged; charging the
                // source would hold every other subject. It is passed over; the
                // indexed due list and the alarm never read such a row at all.
                DueEntry::UnreadableSubject { .. } => {}
            }
        }
        (work, progress, false)
    }

    async fn fail_unreadable_row(
        &self,
        control: OrderedRowControl,
        key: InstanceKey,
        reason: CorruptReason,
    ) -> bool {
        self.fail_unreadable_subject(
            &(control.attempt_subject)(key),
            control.retirement_threshold,
            reason,
        )
        .await
    }

    /// Charge only this subject when its gate allows another attempt.
    /// Returns whether Central's store failed.
    pub async fn fail_unreadable_subject(
        &self,
        subject: &EngineSubject,
        threshold: RetirementThreshold,
        reason: CorruptReason,
    ) -> bool {
        let (_, central_down) = self
            .run_attempt_controlled_unit(subject, threshold, async |_| {
                Err(LegacyUnitOutcome::from(StoreFailure::Corrupt { reason }))
            })
            .await;
        central_down
    }

    /// Test support records each in-order row's start as that row runs.
    fn record_ordered_row_start(
        &self,
        now: EngineTime,
        machine_kind: MachineKind,
        key: &InstanceKey,
    ) {
        #[cfg(feature = "test-support")]
        self.due_batch_state()
            .record_unit_start(fleet_runtime::DueUnitStart {
                batch_start_unix_millis: now.timestamp_millis(),
                machine_kind: machine_kind.0.to_owned(),
                subject_key: key.0.clone(),
            });
        #[cfg(not(feature = "test-support"))]
        let _ = (now, machine_kind, key);
    }
}
