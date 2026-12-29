//! The binding uncertainty record used at admission and at lane acceptance.

use crate::provider_operation_custody::{LaneCustodyLookup, LatePromptRepairLookup};
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState, SessionRef,
};
use provider_session_machines::operation_scope::{
    DurableOutcome, OperationScope, apply_durable_row_reconciliation,
};
use provider_session_machines::uncertainty_cell_machine::{
    UncertaintyCellMachine, UncertaintyEvent, UncertaintyRefusal, UnknownOutcomes,
};
use state_machine_core::{StateMachine, TransitionError};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_session_store_contracts::ProviderOperationRecord;
use switchboard_session_store_contracts::SessionStoreError;
use tokio::sync::{OnceCell, watch};
use uuid::Uuid;

pub struct BindingUncertainty {
    pub outcomes: OnceCell<Mutex<BindingOutcomes>>,
    pub identity: std::sync::OnceLock<ProviderBindingIdentity>,
    pub(crate) lane_custody: std::sync::OnceLock<Arc<LaneCustodyLookup>>,
    pub(crate) late_prompt_repair: std::sync::OnceLock<Arc<LatePromptRepairLookup>>,
    pub(crate) live_dispatch_blocker: std::sync::OnceLock<Arc<LiveDispatchBlocker>>,
    eligibility: watch::Sender<u64>,
    #[cfg(any(test, feature = "test-support"))]
    pub fixture: crate::binding_store_fixture::BindingStoreFixture,
}

pub(crate) struct LiveDispatchConflict {
    pub operation: OperationId,
    pub is_close: bool,
    pub wait_for_eligibility: bool,
}

type LiveDispatchBlocker =
    dyn Fn(&OperationId, &SessionRef, Option<Uuid>) -> Option<LiveDispatchConflict> + Send + Sync;

impl Default for BindingUncertainty {
    fn default() -> Self {
        Self {
            outcomes: OnceCell::new(),
            identity: Default::default(),
            lane_custody: Default::default(),
            late_prompt_repair: Default::default(),
            live_dispatch_blocker: Default::default(),
            eligibility: watch::channel(0).0,
            #[cfg(any(test, feature = "test-support"))]
            fixture: Default::default(),
        }
    }
}

impl BindingUncertainty {
    pub fn subscribe_eligibility(&self) -> watch::Receiver<u64> {
        self.eligibility.subscribe()
    }

    pub(crate) fn eligibility_changed(&self) {
        self.eligibility
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// Refresh while holding the store guard that established this row.
    pub(crate) fn refresh_durable_row(
        &self,
        row: &ProviderOperationRecord,
        recovery: Option<UnknownRecovery>,
    ) {
        let ConversationBindingIdentity::ExternalProvider { binding } = &row.binding else {
            return;
        };
        if self.identity.get().is_some_and(|identity| {
            binding.endpoint != identity.endpoint
                || binding.generation != identity.generation
                || binding.runtime.provider != identity.runtime.provider
        }) {
            return;
        }
        if let Some(outcomes) = self.outcomes.get() {
            lock(outcomes).refresh_durable_row(row, recovery);
            self.eligibility_changed();
        }
    }

    pub(crate) fn preserve_residual(
        &self,
        operation: &OperationId,
        kind: Option<ProviderOperationKind>,
        target: Option<SessionRef>,
        observed: Result<Option<ProviderOperationRecord>, SessionStoreError>,
    ) {
        match observed {
            Ok(Some(row)) => self.refresh_durable_row(&row, None),
            Ok(None) => {}
            Err(_) => {
                if kind.is_none_or(ProviderOperationKind::unknown_outcome_blocks)
                    && let Some(record) = self.outcomes.get()
                {
                    lock(record).record_unknown(operation.clone(), target, UnknownRecovery::Blocks);
                    self.eligibility_changed();
                }
            }
        }
    }
}

pub fn lock(record: &Mutex<BindingOutcomes>) -> MutexGuard<'_, BindingOutcomes> {
    record.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub struct BindingOutcomes {
    unknown: UnknownOutcomes<OperationId, OperationScope<SessionRef>>,
    recoverable: BTreeMap<OperationId, (SessionRef, UnknownRecovery)>,
    pending_dispatches: BTreeMap<OperationId, (SessionRef, Uuid)>,
    /// The account of every create this runtime admitted, kept until the runtime ends.
    /// It limits the create to its account whatever its stored row says later, also
    /// when that row cannot be read or the create is reconciled a second time.
    create_accounts: BTreeMap<OperationId, Uuid>,
}

/// Blocks intersecting decisions until an exact mark or undo has been projected.
pub struct PendingDispatch {
    binding: Arc<BindingUncertainty>,
    operation: OperationId,
    attempt: Uuid,
}

impl PendingDispatch {
    pub fn attempt(&self) -> Uuid {
        self.attempt
    }
}

impl Drop for PendingDispatch {
    fn drop(&mut self) {
        if let Some(record) = self.binding.outcomes.get() {
            let mut record = lock(record);
            if record
                .pending_dispatches
                .get(&self.operation)
                .is_some_and(|(_, attempt)| *attempt == self.attempt)
            {
                record.pending_dispatches.remove(&self.operation);
            }
            self.binding.eligibility_changed();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnknownRecovery {
    Blocks,
    /// The registrar lost the result before the local harness was touched.
    SavedChange,
    RetiredClose,
    RetiredRestore,
}

impl BindingOutcomes {
    pub fn pending_dispatches_for<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> impl Iterator<Item = &'a OperationId> {
        self.pending_dispatches
            .iter()
            .filter_map(move |(operation, (held, _))| (held == target).then_some(operation))
    }

    pub(crate) fn begin_dispatch(
        &mut self,
        binding: Arc<BindingUncertainty>,
        operation: OperationId,
        target: SessionRef,
    ) -> Option<PendingDispatch> {
        let std::collections::btree_map::Entry::Vacant(entry) =
            self.pending_dispatches.entry(operation.clone())
        else {
            return None;
        };
        let attempt = Uuid::now_v7();
        entry.insert((target, attempt));
        Some(PendingDispatch {
            binding,
            operation,
            attempt,
        })
    }

    pub(crate) fn keep_create_account(&mut self, operation: OperationId, account: Uuid) {
        self.create_accounts.insert(operation, account);
    }

    fn record_reconciled(&mut self, operation: OperationId) {
        self.recoverable.remove(&operation);
        self.apply(UncertaintyEvent::Reconciled { operation });
    }

    fn refresh_durable_row(
        &mut self,
        row: &ProviderOperationRecord,
        recovery: Option<UnknownRecovery>,
    ) {
        if !row.operation_kind.unknown_outcome_blocks() {
            self.record_reconciled(row.operation_id.clone());
            return;
        }
        let account = self
            .create_accounts
            .get(&row.operation_id)
            .copied()
            .or(row.antigravity_account_id);
        let outcome = if row.effect != ProviderOperationEffect::Unknown {
            DurableOutcome::Known
        } else if row.stage == ProviderOperationStage::Terminal
            && row.reconciliation_state == ProviderReconciliationState::NotReconcilable
        {
            DurableOutcome::TerminalNotReconcilable
        } else {
            DurableOutcome::Unknown
        };
        if !apply_durable_row_reconciliation(
            row.operation_kind == ProviderOperationKind::ConversationPrompt,
            outcome,
        ) {
            self.record_reconciled(row.operation_id.clone());
            return;
        }
        let recovery = recovery
            .or_else(|| {
                self.recoverable
                    .get(&row.operation_id)
                    .map(|(_, recovery)| *recovery)
            })
            .or_else(|| {
                (matches!(
                    row.operation_kind,
                    ProviderOperationKind::ConversationClose
                        | ProviderOperationKind::ConversationReopen
                ) && row.stage == ProviderOperationStage::Terminal)
                    .then_some(UnknownRecovery::SavedChange)
            })
            .or_else(|| {
                (row.operation_kind.is_restore() && row.stage == ProviderOperationStage::Terminal)
                    .then_some(UnknownRecovery::RetiredRestore)
            })
            .unwrap_or(UnknownRecovery::Blocks);
        self.record_reconciled(row.operation_id.clone());
        self.record_scoped_unknown(
            row.operation_id.clone(),
            row.operation_kind,
            row.target.clone(),
            account,
            recovery,
        );
    }

    /// The unknown outcome of work on a session. A create has none and is never recorded.
    pub(crate) fn record_unknown(
        &mut self,
        operation: OperationId,
        target: Option<SessionRef>,
        recovery: UnknownRecovery,
    ) {
        let kind = ProviderOperationKind::ConversationPrompt;
        self.record_scoped_unknown(operation, kind, target, None, recovery);
    }
    pub(crate) fn record_scoped_unknown(
        &mut self,
        operation: OperationId,
        kind: ProviderOperationKind,
        target: Option<SessionRef>,
        account: Option<Uuid>,
        recovery: UnknownRecovery,
    ) {
        if !kind.unknown_outcome_blocks() {
            return;
        }
        if recovery != UnknownRecovery::Blocks
            && let Some(target) = &target
        {
            self.recoverable
                .insert(operation.clone(), (target.clone(), recovery));
        }
        let account = self.create_accounts.get(&operation).copied().or(account);
        self.apply(UncertaintyEvent::BecameUnknown {
            operation,
            target: OperationScope::for_target(target, account).uncertainty_key(),
        });
    }

    pub fn blockers(
        &self,
        target: Option<&SessionRef>,
        can_recover_close: bool,
    ) -> Vec<OperationId> {
        self.scoped_blockers(target, None, can_recover_close, false)
    }

    /// Central has confirmed this target's current state. The old RPC
    /// answer remains unknown in its own operation record.
    pub(crate) fn saved_state_confirmed(&mut self, target: &SessionRef) {
        for operation in self.blockers(Some(target), false) {
            if matches!(self.recoverable.get(&operation),
                Some((held, UnknownRecovery::SavedChange)) if held == target)
            {
                self.record_reconciled(operation);
            }
        }
    }

    pub(crate) fn scoped_blockers(
        &self,
        target: Option<&SessionRef>,
        account: Option<Uuid>,
        can_recover_close: bool,
        saved_change: bool,
    ) -> Vec<OperationId> {
        let result = UncertaintyCellMachine::transition(
            &self.unknown,
            UncertaintyEvent::AdmissionCheck {
                target: OperationScope::for_target(target.cloned(), account).uncertainty_key(),
            },
        );
        let Err(TransitionError::Domain(UncertaintyRefusal::EarlierOutcomeUnknown {
            mut operations,
        })) = result
        else {
            return Vec::new();
        };
        operations.retain(|operation| match self.recoverable.get(operation) {
            Some((held, UnknownRecovery::SavedChange)) if Some(held) == target => !saved_change,
            Some((held, UnknownRecovery::RetiredRestore)) if Some(held) == target => false,
            Some((held, UnknownRecovery::RetiredClose)) if Some(held) == target => {
                !can_recover_close
            }
            _ => true,
        });
        operations
    }

    fn apply(&mut self, event: UncertaintyEvent<OperationId, OperationScope<SessionRef>>) {
        if let Ok((next, _effects)) = UncertaintyCellMachine::transition(&self.unknown, event) {
            self.unknown = next;
        }
    }
}

#[cfg(test)]
#[path = "binding_dispatch_permit_test.rs"]
mod tests;
