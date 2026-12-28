//! Keep the alarm obligation with ordered writes until their owner commits.
use crate::{DueTableChange, RunningPass};
use central_storage::{AlarmUpdate, EngineAlarmPlan, GuardedStatement, StatementBatch};

/// A projection cannot be extended into a raw statement vector.
///
/// ```compile_fail
/// fn lose_alarm(plan: fleet_engine::DueWritePlan, writes: &mut Vec<central_storage::GuardedStatement>) {
///     writes.extend(plan);
/// }
/// ```
#[must_use]
#[derive(Debug, Default)]
pub struct DueWritePlan {
    statements: Vec<GuardedStatement>,
    recompute: bool,
}

impl From<Vec<GuardedStatement>> for DueWritePlan {
    fn from(statements: Vec<GuardedStatement>) -> Self {
        Self {
            statements,
            recompute: false,
        }
    }
}

impl DueWritePlan {
    pub(crate) fn projection(change: &DueTableChange, statements: Vec<GuardedStatement>) -> Self {
        let recompute = match change {
            DueTableChange::RemoveItem(_) => false,
            DueTableChange::PublishItem(_)
            | DueTableChange::PublishInsertedItem(_)
            | DueTableChange::RefreshAttempt(_) => true,
        };
        Self {
            statements,
            recompute,
        }
    }

    pub fn push(&mut self, statement: GuardedStatement) {
        self.statements.push(statement);
    }

    pub fn extend(&mut self, statements: impl IntoIterator<Item = GuardedStatement>) {
        self.statements.extend(statements);
    }

    pub fn append(&mut self, plan: Self) {
        self.statements.extend(plan.statements);
        self.recompute |= plan.recompute;
    }

    /// Some commands promise an exact alarm even when the projection did not move.
    pub fn require_recompute(&mut self) {
        self.recompute = true;
    }

    pub fn into_batch(self) -> StatementBatch {
        let alarm = if self.recompute {
            AlarmUpdate::Engine(EngineAlarmPlan::Recompute)
        } else {
            AlarmUpdate::Unchanged
        };
        StatementBatch {
            statements: self.statements,
            alarm,
        }
    }

    /// A running pass already has a stored fallback and publishes the exact
    /// deadline at its end. Its units need no per-row alarm query.
    pub fn finish(self, pass: Option<&RunningPass>) -> StatementBatch {
        match pass {
            Some(_) => StatementBatch {
                statements: self.statements,
                alarm: AlarmUpdate::Unchanged,
            },
            None => self.into_batch(),
        }
    }
}

#[cfg(test)]
#[path = "due_write_plan_test.rs"]
mod tests;
