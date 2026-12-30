//! Execute owner store effects through its session's ordered lane.

use crate::session_owner_task::{OwnerCompletionPort, OwnerTaskError};
use crate::session_store_lane::{
    LaneDispatchKind, SessionStoreLane, SessionStoreOfferError, SessionStoreSettlement,
    SessionStoreTicket, SessionStoreWaitError, SessionStoreWrite,
};
use crate::{binding_dispatch_permit::UnknownRecovery, session_close_evidence::classify_close};
use collaboration_protocol::{
    OperationId, ProviderOperationEffect, ProviderPromptStopReason, ProviderReconciliationState,
};
use provider_session_machines::{
    ProviderSettingKind,
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        EffectOutcome, OwnerAddress, OwnerEvent, OwnerInput, OwnerSetting, RemoteEffect,
        RestoreDisposition, SessionOwnerReply, SessionSnapshot, SessionStoreRequest,
        SessionStoreResult,
    },
    session_setting_machine::SettingApplication,
};
use router_clock::ClockInstant;
use session_event_model::StopReason;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
};
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[derive(Clone)]
pub struct SessionOwnerStorage {
    lane: SessionStoreLane,
    tasks: TaskTracker,
    snapshots: watch::Receiver<SessionSnapshot>,
    setup_reads: Arc<Mutex<HashMap<LoadAttempt, Box<ProviderSessionRecord>>>>,
    explicit_setups: Arc<Mutex<HashMap<LoadAttempt, Box<ProviderSessionRecord>>>>,
    delivery_restores: Arc<Mutex<HashSet<LoadAttempt>>>,
    explicit_settings: Arc<Mutex<HashMap<SettingApplication, String>>>,
    parked_dispatches: Arc<Mutex<HashMap<uuid::Uuid, CancellationToken>>>,
}

impl SessionOwnerStorage {
    pub(crate) fn save_provider_resume_session_id(
        &self,
        owner: OwnerAddress,
        id: collaboration_protocol::SessionId,
    ) -> Result<(), OwnerTaskError> {
        // Enqueue before returning, so a subsequent setup read cannot overtake this write.
        let ticket = self
            .lane
            .offer(
                owner.incarnation,
                SessionStoreWrite::SaveProviderResumeSessionId(id),
            )
            .map_err(|_| OwnerTaskError::ExecutorStopped)?;
        self.tasks.spawn(async move {
            if let Err(error) = ticket.settlement().await {
                tracing::error!(%error,"failed to save the provider conversation for reload");
            }
        });
        Ok(())
    }
    #[cfg(all(any(test, feature = "test-support"), debug_assertions))]
    pub fn try_recovered_mark_for_test(
        &self,
        owner: provider_session_machines::session_owner::OwnerIncarnation,
        mark: crate::session_store_lane::MarkedInput,
    ) -> Result<SessionStoreTicket, SessionStoreOfferError> {
        self.lane
            .offer(owner, SessionStoreWrite::MarkDispatch(mark))
    }

    pub fn new(
        lane: SessionStoreLane,
        tasks: TaskTracker,
        snapshots: watch::Receiver<SessionSnapshot>,
    ) -> Self {
        Self {
            lane,
            tasks,
            snapshots,
            setup_reads: Arc::default(),
            explicit_setups: Arc::default(),
            delivery_restores: Arc::default(),
            explicit_settings: Arc::default(),
            parked_dispatches: Arc::default(),
        }
    }

    pub(crate) fn task_tracker(&self) -> TaskTracker {
        self.tasks.clone()
    }

    pub(crate) fn release_dispatch_wait(&self, reply: &SessionOwnerReply) {
        let input = match reply {
            SessionOwnerReply::InputUnsent { input, .. }
            | SessionOwnerReply::InputFinished { input, .. }
            | SessionOwnerReply::PromptCompleted { input, .. }
            | SessionOwnerReply::PromptFailed { input, .. }
            | SessionOwnerReply::PromptCancelUnconfirmed { input }
            | SessionOwnerReply::SteerInvalidReply { input }
            | SessionOwnerReply::SteerStarted { input, .. } => input,
            _ => return,
        };
        if let Some(wait) = lock(&self.parked_dispatches).remove(&input.operation) {
            wait.cancel();
        }
    }

    pub(crate) fn stop_dispatch_waits(&self) {
        for (_, wait) in lock(&self.parked_dispatches).drain() {
            wait.cancel();
        }
    }

    pub(crate) fn take_setup(&self, attempt: LoadAttempt) -> Option<Box<ProviderSessionRecord>> {
        lock(&self.setup_reads).remove(&attempt)
    }

    pub(crate) fn expect_explicit_restore(
        &self,
        attempt: LoadAttempt,
        record: Box<ProviderSessionRecord>,
    ) {
        lock(&self.explicit_setups).insert(attempt, record);
    }

    pub(crate) fn explicit_working_directory(
        &self,
        attempt: LoadAttempt,
    ) -> Option<std::path::PathBuf> {
        lock(&self.explicit_setups)
            .get(&attempt)
            .map(|record| std::path::PathBuf::from(String::from(record.working_directory.clone())))
    }

    pub(crate) fn forget_restore(&self, attempt: LoadAttempt) {
        lock(&self.explicit_setups).remove(&attempt);
        lock(&self.delivery_restores).remove(&attempt);
        lock(&self.setup_reads).remove(&attempt);
    }

    pub(crate) fn expect_delivery_restore(&self, attempt: LoadAttempt) {
        lock(&self.delivery_restores).insert(attempt);
    }

    pub(crate) fn save_creation_selection(
        &self,
        address: OwnerAddress,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<SessionStoreTicket, SessionStoreOfferError> {
        self.lane.offer(
            address.incarnation,
            SessionStoreWrite::SaveSelection { model, effort },
        )
    }

    pub(crate) fn expect_confirmed_setting(&self, setting: OwnerSetting, asked: String) {
        if setting.kind != ProviderSettingKind::Fast {
            lock(&self.explicit_settings).insert(setting.change.attempt, asked);
        }
    }

    pub(crate) fn forget_setting(&self, setting: OwnerSetting) {
        lock(&self.explicit_settings).remove(&setting.change.attempt);
    }

    pub(crate) fn defer_queued_admission(
        &self,
        owner: provider_session_machines::session_owner::OwnerIncarnation,
        admission: switchboard_session_store_contracts::ProviderOperationAdmission,
    ) -> Result<(), SessionStoreOfferError> {
        self.lane.defer_queued_admission(owner, admission)
    }

    pub(crate) fn release_queued_admission(
        &self,
        owner: provider_session_machines::session_owner::OwnerIncarnation,
        operation: &OperationId,
    ) {
        self.lane.release_queued_admission(owner, operation);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn notice_queued_setting(&self) {
        self.lane
            .notice_fixture_wait(crate::binding_store_fixture::BindingFixtureWait::ExplicitSetting);
    }

    pub(crate) fn execute(
        &self,
        address: OwnerAddress,
        request: SessionStoreRequest,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let owner = address.incarnation;
        match request {
            SessionStoreRequest::ReadRestoreSetup(run) => {
                let setup_reads = Arc::clone(&self.setup_reads);
                let explicit_setups = Arc::clone(&self.explicit_setups);
                self.report(
                    address,
                    || self.lane.read_setup(owner),
                    completions,
                    move |receipt| {
                        let outcome = match receipt {
                            Ok(SessionStoreSettlement::SetupClosed) => {
                                return SessionStoreResult::RestoreSetupClosed(run);
                            }
                            Ok(SessionStoreSettlement::Setup(Some(setup))) => {
                                if let Some(explicit) = lock(&explicit_setups).get_mut(&run.attempt)
                                {
                                    explicit.resume = setup.resume.clone();
                                }
                                lock(&setup_reads).insert(run.attempt, setup);
                                EffectOutcome::Applied
                            }
                            Ok(SessionStoreSettlement::Setup(None)) => {
                                let explicit = lock(&explicit_setups).get(&run.attempt).cloned();
                                if let Some(explicit) = explicit {
                                    lock(&setup_reads).insert(run.attempt, explicit);
                                    EffectOutcome::Applied
                                } else {
                                    EffectOutcome::Failed
                                }
                            }
                            Ok(_) => EffectOutcome::Failed,
                            Err(error) => store_error(&error),
                        };
                        SessionStoreResult::RestoreSetup { run, outcome }
                    },
                )
            }
            SessionStoreRequest::MarkDispatch(mark) => self.report_dispatch(
                address,
                mark.input,
                LaneDispatchKind::Prompt,
                None,
                completions,
            ),
            SessionStoreRequest::MarkQueuedDispatch(input) => self.report_dispatch(
                address,
                input,
                LaneDispatchKind::QueuedPrompt,
                None,
                completions,
            ),
            SessionStoreRequest::MarkSteerDispatch(input) => {
                self.report_dispatch(address, input, LaneDispatchKind::Steer, None, completions)
            }
            SessionStoreRequest::UndoDispatch(input) => {
                let operation = operation_id(input.operation)?;
                let undo_input = input.clone();
                self.report(
                    address,
                    || {
                        self.lane.offer_dispatch(
                            owner,
                            operation,
                            undo_input,
                            LaneDispatchKind::Undo,
                            None,
                            None,
                        )
                    },
                    completions,
                    move |receipt| SessionStoreResult::UndoDispatch {
                        input,
                        outcome: store_effect(receipt),
                    },
                )
            }
            SessionStoreRequest::ReconcileLateCancelledPrompt(input) => {
                let operation = operation_id(input.operation)?;
                let repair_input = Box::new(input.clone());
                self.report(
                    address,
                    || {
                        self.lane.offer(
                            owner,
                            SessionStoreWrite::ReconcileLateCancelledPrompt {
                                operation,
                                input: repair_input,
                            },
                        )
                    },
                    completions,
                    move |receipt| SessionStoreResult::LateCancelledPromptReconciled {
                        input,
                        outcome: store_effect(receipt),
                    },
                )
            }
            SessionStoreRequest::RecordTerminal { write, reply } => {
                if let SessionOwnerReply::RestoreFinished(result) = reply.as_ref()
                    && lock(&self.delivery_restores).remove(&result.attempt.attempt)
                {
                    return Ok(Some(OwnerEvent::Store(SessionStoreResult::Terminal {
                        write,
                        outcome: EffectOutcome::Applied,
                    })));
                }
                let persisted_restore =
                    if let SessionOwnerReply::RestoreFinished(result) = reply.as_ref() {
                        let explicit = lock(&self.explicit_setups).remove(&result.attempt.attempt);
                        if matches!(result.disposition, RestoreDisposition::Restored { .. }) {
                            explicit
                                .map(|record| {
                                    operation_id(result.attempt.attempt.0).map(|operation| {
                                        SessionStoreWrite::ActivatedSession { operation, record }
                                    })
                                })
                                .transpose()?
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let Some(request) = persisted_restore.or(terminal_write(&reply)?) else {
                    return Ok(Some(OwnerEvent::Store(SessionStoreResult::Terminal {
                        write,
                        outcome: EffectOutcome::Applied,
                    })));
                };
                self.report(
                    address,
                    || self.lane.offer(owner, request),
                    completions,
                    move |receipt| SessionStoreResult::Terminal {
                        write,
                        outcome: store_effect(receipt),
                    },
                )
            }
            SessionStoreRequest::RecordConfirmedSetting { setting, value } => {
                let asked = lock(&self.explicit_settings).remove(&setting.change.attempt);
                // A harness may echo defaults for unrelated settings. Only an explicit
                // command can change the setup of the next run.
                let write = asked.and_then(|requested| match setting.kind {
                    ProviderSettingKind::Mode => {
                        (requested == value.0).then_some(SessionStoreWrite::SaveMode(value.0))
                    }
                    ProviderSettingKind::Model => Some(SessionStoreWrite::SaveSelection {
                        model: Some(value.0),
                        effort: None,
                    }),
                    ProviderSettingKind::Effort => Some(SessionStoreWrite::SaveSelection {
                        model: None,
                        effort: Some(value.0),
                    }),
                    ProviderSettingKind::Fast => None,
                });
                if let Some(write) = write {
                    self.report(
                        address,
                        || self.lane.offer(owner, write),
                        completions,
                        move |receipt| SessionStoreResult::ConfirmedSetting {
                            setting,
                            outcome: store_effect(receipt),
                        },
                    )
                } else {
                    Ok(Some(OwnerEvent::Store(
                        SessionStoreResult::ConfirmedSetting {
                            setting,
                            outcome: EffectOutcome::Failed,
                        },
                    )))
                }
            }
        }
    }

    pub(crate) fn execute_dispatch_mark(
        &self,
        address: OwnerAddress,
        input: OwnerInput,
        deadline: ClockInstant,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        self.report_dispatch(
            address,
            input,
            LaneDispatchKind::Prompt,
            Some(deadline),
            completions,
        )
    }

    fn report(
        &self,
        address: OwnerAddress,
        offer: impl FnOnce() -> Result<SessionStoreTicket, SessionStoreOfferError>,
        completions: &OwnerCompletionPort,
        outcome: impl FnOnce(
            Result<SessionStoreSettlement, SessionStoreWaitError>,
        ) -> SessionStoreResult
        + Send
        + 'static,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve(address)?;
        let ticket = match offer() {
            Ok(ticket) => ticket,
            Err(error) => {
                return Ok(Some(OwnerEvent::Store(outcome(Err(match error {
                    SessionStoreOfferError::EarlierOutcomeUnknown { operation } => {
                        SessionStoreWaitError::EarlierOutcomeUnknown { operation }
                    }
                    SessionStoreOfferError::Replaced
                    | SessionStoreOfferError::Stopped
                    | SessionStoreOfferError::DispatchBusy { .. } => SessionStoreWaitError::Stopped,
                })))));
            }
        };
        self.tasks.spawn(async move {
            completion.send(OwnerEvent::Store(outcome(ticket.settlement().await)));
        });
        Ok(None)
    }
}

#[path = "session_owner_dispatch_mark.rs"]
mod dispatch_mark;
pub(crate) use dispatch_mark::RECORDING_WAIT_NOTICE;

fn lock<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn operation_id(id: uuid::Uuid) -> Result<OperationId, OwnerTaskError> {
    OperationId::try_from(id.to_string()).map_err(|_| OwnerTaskError::ExecutorStopped)
}

fn store_effect(result: Result<SessionStoreSettlement, SessionStoreWaitError>) -> EffectOutcome {
    result.map_or_else(|error| store_error(&error), |_| EffectOutcome::Applied)
}

fn store_error(error: &SessionStoreWaitError) -> EffectOutcome {
    match error {
        SessionStoreWaitError::Elapsed
        | SessionStoreWaitError::Store(
            switchboard_session_store_contracts::SessionStoreError::CommitOutcomeUnknown,
        ) => EffectOutcome::Unknown,
        SessionStoreWaitError::Stopped
        | SessionStoreWaitError::EarlierOutcomeUnknown { .. }
        | SessionStoreWaitError::Store(_) => EffectOutcome::Failed,
    }
}

fn terminal_write(reply: &SessionOwnerReply) -> Result<Option<SessionStoreWrite>, OwnerTaskError> {
    let recovery = match reply {
        SessionOwnerReply::CloseFinished { outcome, .. } if outcome.locally_retired() => {
            UnknownRecovery::RetiredClose
        }
        SessionOwnerReply::RestoreFinished(_) => UnknownRecovery::RetiredRestore,
        _ => UnknownRecovery::Blocks,
    };
    let (operation, effect, reconciliation, stop_reason) = match reply {
        SessionOwnerReply::CloseFinished { run, outcome } => {
            let close = classify_close(*outcome);
            (
                operation_id(run.attempt.0)?,
                close.effect,
                close.reconciliation,
                None,
            )
        }
        SessionOwnerReply::RestoreFinished(result) => {
            let remote = match result.disposition {
                RestoreDisposition::Restored { .. } => RemoteEffect::Applied,
                RestoreDisposition::Retired { remote, .. } => remote,
            };
            let (effect, reconciliation) = terminal_evidence(remote);
            (
                operation_id(result.attempt.attempt.0)?,
                effect,
                reconciliation,
                None,
            )
        }
        SessionOwnerReply::InputFinished { input, remote }
        | SessionOwnerReply::PromptFailed { input, remote, .. } => {
            let (effect, reconciliation) = terminal_evidence(*remote);
            (operation_id(input.operation)?, effect, reconciliation, None)
        }
        SessionOwnerReply::PromptCancelUnconfirmed { input }
        | SessionOwnerReply::SteerInvalidReply { input } => (
            operation_id(input.operation)?,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::Unresolved,
            None,
        ),
        SessionOwnerReply::InputUnsent { input, .. } => (
            operation_id(input.operation)?,
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
            None,
        ),
        SessionOwnerReply::SteerStarted { input, .. } => (
            operation_id(input.operation)?,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            None,
        ),
        SessionOwnerReply::PromptCompleted { input, completion } => (
            operation_id(input.operation)?,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            (!matches!(completion.stop_reason, StopReason::Unknown(_)))
                .then(|| stop_reason(&completion.stop_reason)),
        ),
        SessionOwnerReply::SettingFinished { .. }
        | SessionOwnerReply::SettingKept { .. }
        | SessionOwnerReply::SettingNotSent { .. }
        | SessionOwnerReply::ModelFastFinished { .. } => {
            return Ok(None);
        }
    };
    Ok(Some(SessionStoreWrite::Terminal {
        operation,
        effect,
        reconciliation,
        stop_reason,
        recovery,
        cancelled_input: match reply {
            SessionOwnerReply::PromptCancelUnconfirmed { input } => Some(Box::new(input.clone())),
            _ => None,
        },
    }))
}

fn terminal_evidence(
    remote: RemoteEffect,
) -> (ProviderOperationEffect, ProviderReconciliationState) {
    match remote {
        RemoteEffect::None => (
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
        ),
        RemoteEffect::Applied => (
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
        ),
        RemoteEffect::Unknown => (
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::Unresolved,
        ),
    }
}

pub(crate) fn stop_reason(reason: &StopReason) -> ProviderPromptStopReason {
    match reason {
        StopReason::EndTurn => ProviderPromptStopReason::EndTurn,
        StopReason::MaxTokens => ProviderPromptStopReason::MaxTokens,
        StopReason::MaxTurnRequests => ProviderPromptStopReason::MaxTurnRequests,
        StopReason::Refusal => ProviderPromptStopReason::Refusal,
        StopReason::Cancelled => ProviderPromptStopReason::Cancelled,
        StopReason::Unknown(reason) => ProviderPromptStopReason::Unknown(reason.clone()),
    }
}
