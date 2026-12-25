//! Settle failed-owner callers and start the registry's successor.

use super::{SessionOwnerAddress, SessionOwnerDoor};
use crate::session_access_log::{self, TaskFailure, TaskRecovery};
#[cfg(any(test, feature = "test-support"))]
use crate::session_owner_preparation_fixture::ControllerPanic;
use crate::session_owner_task::{OwnerCommandRefusal, OwnerTaskError, SessionOwnerTask};
use crate::{
    session_owner_calls::SessionOwnerCalls, session_owner_execution::SessionOwnerExecution,
    session_owner_registry::FailedOwnerSettlement, session_store_lane::SessionStoreSettlement,
};
use collaboration_protocol::SessionRef;
use provider_session_machines::{
    session_owner::{
        OwnerEvidence, RemoteEffect, RevokeReason, SessionOwnerCommand, SessionOwnerReply,
        owner_recovery::{
            SettingHolds, failed_owner_non_input_reply, owner_input_proved_unsent,
            plan_recovery_seeds, retired_restore,
        },
    },
    session_setting_machine::SettingApplication,
};
use session_event_model::InputId;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::oneshot;
use uuid::Uuid;

pub(super) struct CallsStopGuard(Option<Arc<SessionOwnerCalls>>);

impl CallsStopGuard {
    pub(super) fn new(calls: &Arc<SessionOwnerCalls>) -> Self {
        Self(Some(calls.clone()))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for CallsStopGuard {
    fn drop(&mut self) {
        if let Some(calls) = self.0.take() {
            calls.stop();
        }
    }
}

/// Join before replacing the owner. Unpublished wakes have returned their senders by then.
pub(super) async fn run_supervised_attempt(
    attempt: tokio::task::JoinHandle<Result<(), OwnerTaskError>>,
) -> Result<(), TaskFailure> {
    match attempt.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(OwnerTaskError::ExecutorStopped)) => Err(TaskFailure::ExecutorStopped),
        Err(error) if error.is_panic() => Err(TaskFailure::Panicked),
        Err(_) => Err(TaskFailure::Cancelled),
    }
}

impl SessionOwnerDoor {
    pub fn install_approval_binding_hook(
        &self,
        hook: Arc<dyn crate::session_authority::SessionApprovalHookPort>,
    ) {
        self.registry.install_approval_binding_hook(hook);
    }

    pub(crate) fn retire_approval_binding(&self, target: &SessionRef) {
        self.registry.retire_approval_binding(target);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulate_stale_run_close_for_test(
        &self,
        target: &SessionRef,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        generation: provider_session_machines::SessionGeneration,
    ) -> bool {
        self.registry
            .close_approval_run_for_test(target, incarnation, generation)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn run_registered(
        self: &Arc<Self>,
        target: SessionRef,
        task: SessionOwnerTask,
        ports: SessionOwnerExecution,
        owner: Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) {
        Self::run_registered_inner(self, target, task, ports, owner, work_roots)
    }

    pub(super) fn run_registered_inner(
        self: &Arc<Self>,
        target: SessionRef,
        mut task: SessionOwnerTask,
        mut ports: SessionOwnerExecution,
        mut owner: Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) {
        let weak = Arc::downgrade(self);
        let stop = self.shutdown.clone();
        let intake_ended = self.intake_ended.clone();
        let session_task = self.session_tasks.token();
        let tasks = self.tasks.clone();
        self.tasks.spawn(async move {
            let _session_task = session_task;
            loop {
                let mut guard = CallsStopGuard::new(&owner.calls);
                let attempt =
                    tasks.spawn(task.run_with_intake(ports, stop.clone(), intake_ended.clone()));
                #[cfg(any(test, feature = "test-support"))]
                let _installed = owner.task_abort.set(attempt.abort_handle());
                let Err(failure) = run_supervised_attempt(attempt).await else {
                    return;
                };
                let backlog = owner.saves.status();
                debug_assert!(
                    owner.snapshots().has_changed().is_err(),
                    "recovery requires a stopped publisher"
                );
                #[cfg(any(test, feature = "test-support"))]
                owner.preparation_fixture.wait_before_recovery().await;
                let Some((next_task, next_ports, next_owner)) = weak.upgrade().and_then(|door| {
                    door.recover_failed_task(&target, &owner, work_roots.clone(), failure, backlog)
                }) else {
                    return;
                };
                guard.disarm();
                task = next_task;
                ports = next_ports;
                owner = next_owner;
            }
        });
    }

    pub(super) fn recover_failed_task(
        &self,
        target: &SessionRef,
        previous: &Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
        failure: TaskFailure,
        backlog: switchboard_session_events::SaveStatus,
    ) -> Option<(
        SessionOwnerTask,
        SessionOwnerExecution,
        Arc<SessionOwnerAddress>,
    )> {
        let successor = self.recover_session_inner(target, previous, work_roots);
        if self.retired.is_cancelled()
            || self.intake_ended.is_cancelled()
            || self.shutdown.is_cancelled()
        {
            return successor;
        }
        let outcome = if successor.is_some() {
            TaskRecovery::Replaced
        } else {
            TaskRecovery::Lost
        };
        let snapshots = previous.snapshots();
        let last = snapshots.borrow();
        let turn_running = last.unattributed_running
            || last.turn != provider_session_machines::session_turn_machine::SessionTurn::Idle;
        session_access_log::task_recovery(
            &target.session_id,
            failure,
            outcome,
            turn_running,
            backlog,
        );
        successor
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn recover_session(
        &self,
        target: &SessionRef,
        previous: &Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) -> Option<(
        SessionOwnerTask,
        SessionOwnerExecution,
        Arc<SessionOwnerAddress>,
    )> {
        Self::recover_session_inner(self, target, previous, work_roots)
    }

    fn recover_session_inner(
        &self,
        target: &SessionRef,
        previous: &Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) -> Option<(
        SessionOwnerTask,
        SessionOwnerExecution,
        Arc<SessionOwnerAddress>,
    )> {
        if self.intake_ended.is_cancelled() || self.shutdown.is_cancelled() {
            return None;
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.preparation_fixture.take_replacement_refusal() {
            return None;
        }
        #[cfg(any(test, feature = "test-support"))]
        self.preparation_fixture.panic_at(ControllerPanic::Recovery);
        let failed = previous.owner.address.incarnation;
        let asked_inputs = previous
            .calls
            .outstanding_inputs()
            .into_iter()
            .map(|input| input.input)
            .chain(previous.calls.outstanding_setting_inputs())
            .collect();
        let FailedOwnerSettlement {
            replacement,
            handover,
            slot_evidence,
            ..
        } = self
            .registry
            .replace_failed_with(
                target,
                failed,
                self.connection,
                asked_inputs,
                |incarnation, inputs| self.provider.give_up_owner(incarnation, inputs),
            )
            .ok()?;
        let registered = self
            .registry
            .session(target)
            .filter(|session| session.owner.address == replacement.owner.address)?;
        let (successor, ports) = self
            .prepare_adopted(target.clone(), registered, None, Some(failed), work_roots)
            .ok()?;
        let seeds = plan_recovery_seeds(
            &previous.snapshots().borrow(),
            &previous.calls.seeded_setting_holds(),
            &previous.calls.pending_non_inputs(),
            &slot_evidence,
            &mut || SettingApplication(Uuid::now_v7()),
        );
        let seed_acks = enqueue_seeds(&successor, seeds)?;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(target.clone(), successor.clone());
        #[cfg(any(test, feature = "test-support"))]
        self.preparation_fixture.observe_installed_replacement();

        let callers = previous.calls.clone();
        #[cfg(any(test, feature = "test-support"))]
        let pause = self.preparation_fixture.clone();
        let settlement_guard = CallsStopGuard::new(&callers);
        self.tasks.spawn(async move {
            let mut guard = settlement_guard;
            for ack in seed_acks {
                match ack.await {
                    Ok(Ok(())) => {}
                    Err(_) => tracing::debug!("replacement stopped before acknowledging its seed"),
                    Ok(Err(refusal)) => {
                        tracing::error!(?refusal, "new session owner refused a recovery seed");
                        debug_assert!(false, "unexpected seed refusal: {refusal:?}");
                    }
                }
            }
            let mut results = BTreeMap::new();
            for (marked, ticket) in handover.cleanups {
                let saved = matches!(
                    ticket.wait().await,
                    Ok(SessionStoreSettlement::Operation(_)
                        | SessionStoreSettlement::MarkNeverWritten)
                );
                results.insert(marked.input, saved);
            }
            #[cfg(any(test, feature = "test-support"))]
            if let Some(release) = pause.hold_recovery() {
                let _test_withdrew_pause = release.await;
            }
            #[cfg(any(test, feature = "test-support"))]
            pause.panic_at(ControllerPanic::Settlement);
            settle_recovered_callers(&callers, &slot_evidence, results);
            guard.disarm();
        });
        Some((replacement.task, ports, successor))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn settle_recovered_callers_for_test(
        callers: &Arc<SessionOwnerCalls>,
        evidence: &OwnerEvidence,
        saved: BTreeMap<InputId, bool>,
    ) {
        settle_recovered_callers(callers, evidence, saved);
    }
}

fn settle_recovered_callers(
    callers: &Arc<SessionOwnerCalls>,
    evidence: &OwnerEvidence,
    mut saved_by_input: BTreeMap<InputId, bool>,
) {
    for input in callers.outstanding_inputs() {
        let saved = saved_by_input.remove(&input.input).unwrap_or(false);
        let reply = if owner_input_proved_unsent(evidence.get(&input.input)) {
            SessionOwnerReply::InputUnsent {
                input,
                reason: RevokeReason::ConnectionLost,
            }
        } else {
            SessionOwnerReply::InputFinished {
                input,
                remote: RemoteEffect::Unknown,
            }
        };
        callers.settle(reply, saved, None);
    }
    settle_non_inputs(callers, evidence);
    // Any remaining cancellation lacks a definite receipt. Closing it reports unknown.
    callers.stop();
}

fn settle_non_inputs(callers: &Arc<SessionOwnerCalls>, evidence: &OwnerEvidence) {
    let pending_replies = callers.pending_non_inputs();
    for pending in &pending_replies {
        if let Some(reply) = failed_owner_non_input_reply(pending, evidence) {
            callers.settle(reply, false, None);
        }
    }
    debug_assert!(
        callers
            .pending_non_inputs()
            .iter()
            .all(|pending| !pending_replies.contains(pending)),
        "a typed waiter survived failed-owner settlement"
    );
    for (run, sender) in callers.take_dependent_restores() {
        let _caller_gone = sender.send(retired_restore(run));
    }
}

type SeedAck = oneshot::Receiver<Result<(), OwnerCommandRefusal>>;

fn enqueue_seeds(successor: &SessionOwnerAddress, seeds: SettingHolds) -> Option<Vec<SeedAck>> {
    let mut acks = Vec::new();
    let owner = &successor.owner;
    successor.calls.record_seeded_setting_holds(seeds.clone());
    for (kind, seed) in seeds.settings {
        let command = SessionOwnerCommand::SeedSettingHold {
            kind,
            cause: seed.hold.cause,
            observed: seed.hold.observed,
            attempt: seed.attempt,
            requested: seed.requested,
        };
        acks.push(owner.handle.try_submit(owner.address, command).ok()?);
    }
    if let Some(attempt) = seeds.keep_fast_off {
        acks.push(
            owner
                .handle
                .try_submit(
                    owner.address,
                    SessionOwnerCommand::SeedKeepFastOff { attempt },
                )
                .ok()?,
        );
    }
    Some(acks)
}

impl Drop for SessionOwnerDoor {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}
