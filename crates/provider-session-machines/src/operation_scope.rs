//! Only one create may hold a profile. Existing sessions can still run on it.
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum OperationScope<S> {
    Session(S),
    AccountCreate(Uuid),
    BindingWide,
}

impl<S> OperationScope<S> {
    pub fn for_target(target: Option<S>, account: Option<Uuid>) -> Self {
        match (account, target) {
            (Some(id), _) => Self::AccountCreate(id),
            (None, Some(session)) => Self::Session(session),
            (None, None) => Self::BindingWide,
        }
    }
    pub fn uncertainty_key(self) -> Option<Self> {
        match self {
            Self::BindingWide => None,
            other => Some(other),
        }
    }
}

pub fn operation_admission_conflict<S: Eq>(
    existing: OperationScope<S>,
    incoming: OperationScope<S>,
) -> bool {
    existing == OperationScope::BindingWide || existing == incoming
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DurableOutcome {
    Known,
    Unknown,
    TerminalNotReconcilable,
}

pub fn apply_durable_row_reconciliation<S>(
    scope: &OperationScope<S>,
    is_prompt: bool,
    outcome: DurableOutcome,
) -> bool {
    match outcome {
        DurableOutcome::Known => false,
        DurableOutcome::Unknown => true,
        DurableOutcome::TerminalNotReconcilable => {
            !is_prompt && !matches!(scope, OperationScope::AccountCreate(_))
        }
    }
}

#[cfg(test)]
#[path = "operation_scope_test.rs"]
mod tests;
