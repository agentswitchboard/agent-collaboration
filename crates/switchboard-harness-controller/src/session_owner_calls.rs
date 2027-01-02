//! Retain caller payloads until the session owner settles them.

use crate::session_owner_delivery_evidence::OwnerDeliveryEvidence;
use crate::session_owner_notice::NoticeWriterTake;
use crate::session_owner_task::{OwnerCallerWakes, OwnerCompletion};
use collaboration_protocol::ProviderIdentity;
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        AuthorizationTarget, CancelDrainReport, DeliveryPlacement, DispatchAuthorization,
        EffectOutcome, OwnerEvent, OwnerInput, RemoteEffect, RestoreResult, RevokeReason,
        RunAttempt, SessionOwnerReply,
        owner_recovery::{PendingReplyKind, SettingHolds},
    },
    session_turn_machine::TurnId,
};
use session_event_model::{InputId, PreparedPrompt};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::{Notify, oneshot};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

test_visible! {
    #[derive(Default)]
    pub(crate) struct SessionOwnerCalls {
        content: Mutex<BTreeMap<InputId, PreparedPrompt>>,
        notices: Mutex<BTreeMap<InputId, NoticeWriterTake>>,
        outstanding: Mutex<BTreeMap<InputId, OwnerInput>>,
        approvals: Mutex<BTreeMap<InputId, crate::ExternalProviderApprovalContext>>,
        acceptance: Mutex<BTreeMap<Uuid, oneshot::Sender<InputAcceptance>>>,
        delivery_evidence: Mutex<BTreeMap<Uuid, OwnerDeliveryEvidence>>,
        active_turns: Mutex<BTreeMap<TurnId, Uuid>>,
        steer_targets: Mutex<BTreeMap<Uuid, SteerTarget>>,
        replies: Mutex<BTreeMap<Uuid, PendingReply>>,
        seeded_setting_holds: Mutex<SettingHolds>,
        reply_changed: Notify,
        cancels: Mutex<BTreeMap<CancelTarget, oneshot::Sender<CancelReceipt>>>,
        dependent_restores: Mutex<BTreeMap<Uuid, DependentRestore>>,
    }
}

type DependentRestore = (RunAttempt<LoadAttempt>, oneshot::Sender<RestoreResult>);

struct PendingReply {
    sender: oneshot::Sender<OwnedSettlement>,
    kind: PendingReplyKind,
}

pub type CancelReceipt = Result<CancelDrainReport, RevokeReason>;

test_visible! {
    #[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
    pub(crate) enum CancelTarget {
        Turn(SessionGeneration, TurnId),
        Operation(Uuid),
    }
}

struct SteerTarget {
    operation: Option<Uuid>,
    different_approver: Option<ProviderIdentity>,
}

pub struct OwnedSettlement {
    pub settings: Option<provider_session_machines::EffectiveProviderSettings>,
    pub reply: SessionOwnerReply,
    #[cfg(any(test, feature = "test-support"))]
    pub saved: bool,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) saved: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub turn_approver: Option<ProviderIdentity>,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) turn_approver: Option<ProviderIdentity>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputAcceptance {
    QueuePlanChanged,
    Queued,
    Started,
    ProviderStarted,
    Steered { joined_operation: Option<Uuid> },
    Unsent { reason: Option<RevokeReason> },
    Unknown,
}

impl SessionOwnerCalls {
    pub(crate) fn expect_delivery_evidence(
        &self,
        operation: Uuid,
        evidence: OwnerDeliveryEvidence,
    ) {
        lock(&self.delivery_evidence).insert(operation, evidence);
    }

    pub(crate) fn offer_delivery_evidence(
        &self,
        placement: DeliveryPlacement,
        completion: OwnerCompletion,
        tasks: &TaskTracker,
    ) {
        if let Some(evidence) = lock(&self.delivery_evidence).get_mut(&placement.input.operation) {
            evidence.offer(placement, completion, tasks);
        } else {
            completion.send(OwnerEvent::DeliveryEvidence {
                placement,
                outcome: EffectOutcome::Failed,
            });
        }
    }

    pub(crate) fn content(&self, input: &InputId) -> Option<PreparedPrompt> {
        lock(&self.content).get(input).cloned()
    }

    pub(crate) fn take_approval(
        &self,
        input: &InputId,
    ) -> Option<crate::ExternalProviderApprovalContext> {
        lock(&self.approvals).remove(input)
    }

    pub(crate) fn remember_approval(
        &self,
        input: InputId,
        context: crate::ExternalProviderApprovalContext,
    ) {
        lock(&self.approvals).insert(input, context);
    }

    pub(crate) fn deliver_restore(
        self: &Arc<Self>,
        operation: Uuid,
        result: RestoreResult,
        caller_wakes: &mut OwnerCallerWakes,
    ) {
        if let Some((run, caller)) = lock(&self.dependent_restores).remove(&operation) {
            let calls = self.clone();
            caller_wakes.send_or_recover(caller, result, move |sender| {
                lock(&calls.dependent_restores)
                    .entry(operation)
                    .or_insert((run, sender));
            });
        }
    }

    pub fn insert_content(&self, input: &OwnerInput, content: PreparedPrompt) {
        lock(&self.outstanding).insert(input.input.clone(), input.clone());
        lock(&self.content).insert(input.input.clone(), content);
    }

    pub(crate) fn outstanding_inputs(&self) -> Vec<OwnerInput> {
        lock(&self.outstanding).values().cloned().collect()
    }

    pub(crate) fn release_input(&self, input: &InputId) {
        lock(&self.content).remove(input);
        lock(&self.notices).remove(input);
        lock(&self.outstanding).remove(input);
        lock(&self.approvals).remove(input);
    }

    pub fn release_operation(&self, operation: Uuid) {
        lock(&self.replies).remove(&operation);
        self.reply_changed.notify_waiters();
        lock(&self.dependent_restores).remove(&operation);
        lock(&self.acceptance).remove(&operation);
        lock(&self.delivery_evidence).remove(&operation);
        lock(&self.steer_targets).remove(&operation);
    }

    pub(crate) fn stop(&self) {
        *lock(&self.seeded_setting_holds) = SettingHolds::default();
        lock(&self.replies).clear();
        lock(&self.cancels).clear();
        self.reply_changed.notify_waiters();
        lock(&self.dependent_restores).clear();
        lock(&self.content).clear();
        lock(&self.notices).clear();
        lock(&self.outstanding).clear();
        lock(&self.approvals).clear();
        lock(&self.acceptance).clear();
        lock(&self.delivery_evidence).clear();
        lock(&self.active_turns).clear();
        lock(&self.steer_targets).clear();
    }

    pub(crate) fn remember_notice(&self, input: InputId, notice: NoticeWriterTake) {
        lock(&self.notices).insert(input, notice);
    }

    pub(crate) fn notice(&self, input: &InputId) -> Option<NoticeWriterTake> {
        lock(&self.notices).get(input).cloned()
    }

    pub(crate) async fn wait_for_replies(&self) {
        loop {
            let changed = self.reply_changed.notified();
            if lock(&self.replies).is_empty() && lock(&self.cancels).is_empty() {
                return;
            }
            changed.await;
        }
    }

    pub fn expect_cancel(&self, target: CancelTarget) -> Option<oneshot::Receiver<CancelReceipt>> {
        let mut cancels = lock(&self.cancels);
        let std::collections::btree_map::Entry::Vacant(waiter) = cancels.entry(target) else {
            return None;
        };
        let (send, receive) = oneshot::channel();
        waiter.insert(send);
        Some(receive)
    }

    pub(crate) fn forget_cancel(&self, target: CancelTarget) {
        lock(&self.cancels).remove(&target);
        self.reply_changed.notify_waiters();
    }

    pub(crate) fn settle_cancel(
        self: &Arc<Self>,
        authorization: &DispatchAuthorization,
        operation: Uuid,
        receipt: CancelReceipt,
        caller_wakes: &mut OwnerCallerWakes,
    ) {
        let AuthorizationTarget::ExistingTurn { turn } = authorization.target else {
            return;
        };
        self.answer_cancel(
            CancelTarget::Operation(operation),
            receipt.clone(),
            Some(caller_wakes),
        );
        self.answer_cancel(
            CancelTarget::Turn(authorization.run, turn),
            receipt,
            Some(caller_wakes),
        );
    }

    fn answer_cancel(
        self: &Arc<Self>,
        target: CancelTarget,
        receipt: CancelReceipt,
        caller_wakes: Option<&mut OwnerCallerWakes>,
    ) {
        if let Some(waiter) = lock(&self.cancels).remove(&target) {
            if let Some(wakes) = caller_wakes {
                let callers = self.clone();
                wakes.send_or_recover(waiter, receipt, move |waiter| {
                    lock(&callers.cancels).entry(target).or_insert(waiter);
                });
            } else {
                let _caller_gone = waiter.send(receipt);
            }
            self.reply_changed.notify_waiters();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn expect_settlement(&self, operation: Uuid) -> oneshot::Receiver<OwnedSettlement> {
        self.expect_settlement_with_kind(operation, PendingReplyKind::Untyped)
    }

    pub(crate) fn record_seeded_setting_holds(&self, holds: SettingHolds) {
        *lock(&self.seeded_setting_holds) = holds;
    }

    pub fn seeded_setting_holds(&self) -> SettingHolds {
        lock(&self.seeded_setting_holds).clone()
    }

    pub(crate) fn outstanding_setting_inputs(&self) -> Vec<InputId> {
        lock(&self.replies)
            .values()
            .filter_map(|entry| match &entry.kind {
                PendingReplyKind::Setting { input, .. } => Some(input.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn pending_non_inputs(&self) -> Vec<PendingReplyKind> {
        lock(&self.replies)
            .values()
            .filter_map(|entry| match &entry.kind {
                PendingReplyKind::Input | PendingReplyKind::Untyped => None,
                kind => Some(kind.clone()),
            })
            .collect()
    }

    pub(crate) fn take_dependent_restores(&self) -> impl Iterator<Item = DependentRestore> {
        std::mem::take(&mut *lock(&self.dependent_restores)).into_values()
    }

    pub(crate) fn expect_settlement_with_kind(
        &self,
        operation: Uuid,
        kind: PendingReplyKind,
    ) -> oneshot::Receiver<OwnedSettlement> {
        let (sender, receive) = oneshot::channel();
        lock(&self.replies).insert(operation, PendingReply { sender, kind });
        receive
    }

    pub(crate) fn settlement_requested(&self, operation: Uuid) -> bool {
        lock(&self.replies)
            .get(&operation)
            .is_some_and(|reply| !reply.sender.is_closed())
    }

    pub fn expect_acceptance(&self, operation: Uuid) -> oneshot::Receiver<InputAcceptance> {
        let (send, receive) = oneshot::channel();
        lock(&self.acceptance).insert(operation, send);
        receive
    }

    pub(crate) fn accepted(
        self: &Arc<Self>,
        operation: Uuid,
        acceptance: InputAcceptance,
        caller_wakes: Option<&mut OwnerCallerWakes>,
    ) {
        if let Some(waiter) = lock(&self.acceptance).remove(&operation) {
            if let Some(wakes) = caller_wakes {
                let callers = self.clone();
                wakes.send_or_recover(waiter, acceptance, move |waiter| {
                    lock(&callers.acceptance).entry(operation).or_insert(waiter);
                });
            } else {
                let _caller_gone = waiter.send(acceptance);
            }
        }
    }

    pub(crate) fn prompt_taken(
        self: &Arc<Self>,
        input: OwnerInput,
        caller_wakes: &mut OwnerCallerWakes,
    ) {
        self.record_active_turn(&input);
        self.accepted(
            input.operation,
            InputAcceptance::Started,
            Some(caller_wakes),
        );
    }

    pub(crate) fn record_active_turn(&self, input: &OwnerInput) {
        lock(&self.active_turns).insert(input.turn, input.operation);
    }

    pub(crate) fn end_turn(&self, turn: TurnId) {
        lock(&self.active_turns).remove(&turn);
    }

    pub(crate) fn capture_steer_target(
        &self,
        input: &OwnerInput,
        approver: Option<&ProviderIdentity>,
    ) {
        let operation = lock(&self.active_turns).get(&input.turn).copied();
        let different_approver = approver
            .filter(|turn_approver| {
                lock(&self.approvals)
                    .get(&input.input)
                    .is_some_and(|asked| &asked.approver != *turn_approver)
            })
            .cloned();
        lock(&self.steer_targets).insert(
            input.operation,
            SteerTarget {
                operation,
                different_approver,
            },
        );
    }

    pub(crate) fn expect_restore(
        &self,
        operation: Uuid,
        run: RunAttempt<LoadAttempt>,
    ) -> oneshot::Receiver<RestoreResult> {
        let (send, receive) = oneshot::channel();
        lock(&self.dependent_restores).insert(operation, (run, send));
        receive
    }

    pub(crate) fn settle(
        self: &Arc<Self>,
        reply: SessionOwnerReply,
        saved: bool,
        mut caller_wakes: Option<&mut OwnerCallerWakes>,
    ) {
        let mut recovery_input = None;
        let operation = match &reply {
            SessionOwnerReply::RestoreFinished(result) => result.attempt.attempt.0,
            SessionOwnerReply::CloseFinished { run, .. } => run.attempt.0,
            SessionOwnerReply::InputFinished { input, .. }
            | SessionOwnerReply::PromptCompleted { input, .. }
            | SessionOwnerReply::PromptFailed { input, .. }
            | SessionOwnerReply::PromptCancelUnconfirmed { input }
            | SessionOwnerReply::SteerStarted { input, .. }
            | SessionOwnerReply::SteerInvalidReply { input }
            | SessionOwnerReply::InputUnsent { input, .. } => {
                self.release_input(&input.input);
                if caller_wakes.is_some() {
                    recovery_input = Some(input.clone());
                }
                input.operation
            }
            SessionOwnerReply::SettingFinished { setting, .. }
            | SessionOwnerReply::SettingKept { setting }
            | SessionOwnerReply::SettingNotSent { setting, .. }
            | SessionOwnerReply::ModelFastFinished { setting, .. } => setting.change.attempt.0,
        };
        lock(&self.delivery_evidence).remove(&operation);
        let joined = lock(&self.steer_targets).remove(&operation);
        let joined_operation = joined.as_ref().and_then(|target| target.operation);
        if let SessionOwnerReply::InputUnsent { reason, .. } = &reply {
            let receipt = match reason {
                RevokeReason::Cancelled | RevokeReason::QueueCancelled => {
                    Ok(CancelDrainReport::Drained)
                }
                other => Err(*other),
            };
            self.answer_cancel(
                CancelTarget::Operation(operation),
                receipt,
                caller_wakes.as_deref_mut(),
            );
        }
        let acceptance = match &reply {
            SessionOwnerReply::SteerStarted { .. } => InputAcceptance::ProviderStarted,
            SessionOwnerReply::InputFinished {
                remote: RemoteEffect::Applied,
                ..
            } => InputAcceptance::Steered { joined_operation },
            SessionOwnerReply::InputUnsent { reason, .. } => InputAcceptance::Unsent {
                reason: Some(*reason),
            },
            SessionOwnerReply::InputFinished {
                remote: RemoteEffect::None,
                ..
            }
            | SessionOwnerReply::PromptFailed {
                remote: RemoteEffect::None,
                ..
            } => InputAcceptance::Unsent { reason: None },
            _ => InputAcceptance::Unknown,
        };
        self.accepted(operation, acceptance, caller_wakes.as_deref_mut());
        if let Some(PendingReply { sender, kind }) = lock(&self.replies).remove(&operation) {
            let settlement = OwnedSettlement {
                settings: caller_wakes.as_ref().and_then(|w| w.settings.clone()),
                reply,
                saved,
                turn_approver: joined.and_then(|target| target.different_approver),
            };
            if let Some(wakes) = caller_wakes {
                let callers = self.clone();
                wakes.send_or_recover(sender, settlement, move |sender| {
                    // An unpublished reduction exits the task. Recovery still owns the waiter.
                    if let Some(input) = recovery_input {
                        lock(&callers.outstanding)
                            .entry(input.input.clone())
                            .or_insert(input);
                    }
                    lock(&callers.replies)
                        .entry(operation)
                        .or_insert(PendingReply { sender, kind });
                });
            } else {
                let _caller_gone = sender.send(settlement);
            }
            self.reply_changed.notify_waiters();
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
