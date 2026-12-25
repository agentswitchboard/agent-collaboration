//! Test-support faults are consumed at the actual host batch boundary, after
//! core has constructed the real transaction. No stand-in replaces storage.
use central_engine_model::InstanceKey;
use central_storage::{
    AlarmPublicationFailure, AlarmUpdate, BatchOutcome, CorruptReason, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use serde::{Deserialize, Serialize};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkspaceReadStage {
    Caller,
    Workspace,
    Items,
    Confirmation,
    Identity,
    Standing,
}

#[derive(Default)]
pub struct TestFaults {
    workspace_failure: Mutex<Option<(WorkspaceReadStage, StoreFailure)>>,
    rows_written: AtomicUsize,
    alarm_publications: AtomicUsize,
    standing_reads: AtomicUsize,
    commit: Mutex<Option<EngineCommitFault>>,
    read: Mutex<Option<EngineReadFault>>,
    alarm_batch: Mutex<Option<StoreFailure>>,
    alarm_publication: Mutex<Option<AlarmPublicationFailure>>,
    lost_provisioning_reply: AtomicBool,
}

impl TestFaults {
    pub fn arm_workspace_failure(&self, stage: WorkspaceReadStage, failure: StoreFailure) {
        *self
            .workspace_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((stage, failure));
    }

    pub fn check_workspace_stage(&self, stage: WorkspaceReadStage) -> Result<(), StoreFailure> {
        let mut armed = self
            .workspace_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((_, failure)) = armed.take_if(|(target, _)| *target == stage) {
            return Err(failure);
        }
        Ok(())
    }

    pub fn record_batch_outcome(&self, outcome: &BatchOutcome) {
        if let BatchOutcome::Applied {
            rows_affected,
            publication,
        } = outcome
        {
            for rows in rows_affected {
                self.rows_written.fetch_add(
                    usize::try_from(*rows).unwrap_or(usize::MAX),
                    Ordering::Relaxed,
                );
            }
            if !matches!(publication, central_storage::AlarmPublication::Unchanged) {
                self.alarm_publications.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn record_standing_read(&self) {
        self.standing_reads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn standing_reads(&self) -> usize {
        self.standing_reads.load(Ordering::Relaxed)
    }

    pub fn batch_counts(&self) -> (usize, usize) {
        (
            self.rows_written.load(Ordering::Relaxed),
            self.alarm_publications.load(Ordering::Relaxed),
        )
    }

    pub fn arm_lost_provisioning_reply(&self) {
        self.lost_provisioning_reply.store(true, Ordering::SeqCst);
    }

    pub fn take_lost_provisioning_reply(&self) -> bool {
        self.lost_provisioning_reply.swap(false, Ordering::SeqCst)
    }

    pub fn arm_commit(&self, fault: EngineCommitFault) {
        *self.commit.lock().unwrap_or_else(PoisonError::into_inner) = Some(fault);
    }

    pub fn commit_pending(&self) -> bool {
        self.commit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub fn take_commit(&self, batch: &StatementBatch) -> Option<EngineCommitFault> {
        let mut armed = self.commit.lock().unwrap_or_else(PoisonError::into_inner);
        if armed.as_ref().is_some_and(|fault| fault.matches(batch)) {
            armed.take()
        } else {
            None
        }
    }

    /// Direct marks use a typed operation in place of the guarded-batch matcher.
    pub fn take_direct_mark_answer_loss(
        &self,
        message: &workspace_model::MessageId,
    ) -> Option<DirectMarkAnswerLoss> {
        let mut armed = self.commit.lock().unwrap_or_else(PoisonError::into_inner);
        let fault = armed
            .as_ref()
            .filter(|fault| fault.key.0 == message.as_str())?;
        let loss = match fault.kind {
            EngineCommitFaultKind::NotAppliedAnswerLost => DirectMarkAnswerLoss::BeforeApplying,
            EngineCommitFaultKind::AppliedAnswerLost => DirectMarkAnswerLoss::AfterCommit,
            _ => return None,
        };
        armed.take();
        Some(loss)
    }

    pub fn arm_read(&self, fault: EngineReadFault) {
        *self.read.lock().unwrap_or_else(PoisonError::into_inner) = Some(fault);
    }

    pub fn take_read_failure(&self, statement: &Statement) -> Option<StoreFailure> {
        self.take_read_failure_matching(|fault| fault.matches_sql(statement.sql))
    }

    pub fn take_due_read_failure(
        &self,
        kind: fleet_runtime_ports::DueListKind,
    ) -> Option<StoreFailure> {
        self.take_read_failure_matching(|fault| fault.kind == kind.machine_kind())
    }

    fn take_read_failure_matching(
        &self,
        matches: impl FnOnce(&EngineReadFault) -> bool,
    ) -> Option<StoreFailure> {
        let mut armed = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if armed.as_ref().is_some_and(matches) {
            armed.take();
            Some(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "engine.due_list".into(),
                },
            })
        } else {
            None
        }
    }

    pub fn arm_alarm_publication(&self, failure: AlarmPublicationFailure) {
        *self
            .alarm_publication
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(failure);
    }

    pub fn take_alarm_publication_failure(&self) -> Option<AlarmPublicationFailure> {
        self.alarm_publication
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    pub fn arm_alarm_batch(&self, failure: StoreFailure) {
        *self
            .alarm_batch
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(failure);
    }

    pub fn alarm_batch_pending(&self) -> bool {
        self.alarm_batch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub fn take_alarm_batch_failure(&self, batch: &StatementBatch) -> Option<StoreFailure> {
        if batch.statements.is_empty()
            && matches!(
                batch.alarm,
                AlarmUpdate::SetFromQuery(_) | AlarmUpdate::Engine(_)
            )
        {
            self.alarm_batch
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        } else {
            None
        }
    }
}

pub enum DirectMarkAnswerLoss {
    BeforeApplying,
    AfterCommit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineCommitFault {
    pub key: InstanceKey,
    pub kind: EngineCommitFaultKind,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "code",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum EngineCommitFaultKind {
    NotAppliedAnswerLost,
    AppliedAnswerLost,
    Unavailable,
    DatabaseCode(i32),
    /// The batch's guarded statement reports GuardFailed, for the drain cursor
    /// whose real overlap the workspace drain turn makes impossible (P5).
    GuardFailed,
}
impl EngineCommitFault {
    pub fn matches(&self, batch: &StatementBatch) -> bool {
        batch.statements.iter().any(|statement| {
            let sql = statement.statement.sql;
            // Match the signed proof or retained operation ID, including a
            // refusal batch that has no subject write of its own.
            if sql.starts_with("INSERT INTO admin_used_requests\n")
                || sql.starts_with("INSERT INTO runtime_request_log (")
            {
                return matches!(
                    statement.statement.args.first(),
                    Some(SqlValue::Text(request_id)) if request_id == &self.key.0
                );
            }
            (sql.starts_with("UPDATE automation_wakes SET")
                || sql.starts_with("UPDATE automation_schedules SET")
                || sql.starts_with("UPDATE engine_probe_items SET")
                || sql.starts_with("UPDATE mail_workspace_drains SET"))
                && statement
                    .statement
                    .args
                    .iter()
                    .any(|value| matches!(value,SqlValue::Text(key) if key==&self.key.0))
        })
    }
    pub fn before(&self) -> Option<Result<BatchOutcome, StoreFailure>> {
        match self.kind {
            EngineCommitFaultKind::NotAppliedAnswerLost => Some(Err(StoreFailure::AnswerLost)),
            EngineCommitFaultKind::Unavailable => Some(Err(StoreFailure::Unavailable)),
            EngineCommitFaultKind::DatabaseCode(code) => {
                Some(if is_statement_rejected_code(code) {
                    Ok(BatchOutcome::StatementRejected { index: 0 })
                } else {
                    Err(StoreFailure::Unavailable)
                })
            }
            EngineCommitFaultKind::GuardFailed => Some(Ok(BatchOutcome::GuardFailed {
                index: 0,
                rows_affected: 0,
            })),
            EngineCommitFaultKind::AppliedAnswerLost => None,
        }
    }
}
/// SQLite's closed item-rejection codes; FULL/IOERR/BUSY and unknown codes are
/// operational store failures. Both native adapters use the same classification.
pub fn is_statement_rejected_code(code: i32) -> bool {
    matches!(
        code,
        19 | 20 | 531 | 1043 | 1811 | 2323 | 2579 | 2835 | 3091
    )
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineReadFault {
    pub kind: String,
}
impl EngineReadFault {
    fn matches_sql(&self, sql: &str) -> bool {
        sql.starts_with("SELECT subject_key AS \"subject_key?: String\"")
            && match self.kind.as_str() {
                "wake_timer" => sql.contains("FROM wake_due_rows"),
                "automation_timer" => sql.contains("FROM schedule_due_rows"),
                "direct_message" => sql.contains("FROM direct_message_due_rows"),
                "engine_probe" => sql.contains("FROM engine_probe_due_rows"),
                _ => false,
            }
    }
}

/// Test-support counts of notice-unit runs (V2 control gate).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyUnitInvocations {
    /// The due batch ran one due notice window under the central turn.
    pub windows: u64,
    /// The due batch ran the workspace-drain unit.
    pub drains: u64,
    /// A request-triggered drain of one workspace ran (P5 change 5).
    pub request_drains: u64,
}
