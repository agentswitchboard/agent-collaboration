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
        SessionStoreResult, SettingSave, SettingSavePending, SettingSaveRefusal,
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
    requested_settings: Arc<Mutex<HashMap<SettingApplication, String>>>,
    parked_dispatches: Arc<Mutex<HashMap<uuid::Uuid, CancellationToken>>>,
}

impl SessionOwnerStorage {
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
            requested_settings: Arc::default(),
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

    pub(crate) fn expect_confirmed_setting(&self, setting: OwnerSetting, asked: String) {
        if setting.kind != ProviderSettingKind::Fast {
            lock(&self.requested_settings).insert(setting.change.attempt, asked);
        }
    }

    pub(crate) fn forget_setting(&self, setting: OwnerSetting) {
        lock(&self.requested_settings).remove(&setting.change.attempt);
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
                        let mut wanted = std::collections::BTreeMap::new();
                        let outcome = match receipt {
                            Ok(SessionStoreSettlement::Setup(Some(setup))) => {
                                wanted = restore_selections(&setup);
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
                                    wanted = restore_selections(&explicit);
                                    lock(&setup_reads).insert(run.attempt, explicit);
                                    EffectOutcome::Applied
                                } else {
                                    EffectOutcome::Failed
                                }
                            }
                            Ok(_) => EffectOutcome::Failed,
                            Err(error) => store_error(&error),
                        };
                        SessionStoreResult::RestoreSetup {
                            run,
                            outcome,
                            wanted,
                        }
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
                let asked = lock(&self.requested_settings).remove(&setting.change.attempt);
                use switchboard_session_store_contracts::ConfirmedSessionChoice;
                let write = match setting.kind {
                    ProviderSettingKind::Mode => Some(SessionStoreWrite::SaveMode(value.0.clone())),
                    ProviderSettingKind::Model => Some(SessionStoreWrite::SaveChoice(
                        ConfirmedSessionChoice::Model(value.0.clone()),
                    )),
                    ProviderSettingKind::Effort => Some(SessionStoreWrite::SaveChoice(
                        ConfirmedSessionChoice::Effort(value.0.clone()),
                    )),
                    ProviderSettingKind::Fast => None,
                };
                if asked.as_deref() == Some(value.0.as_str())
                    && let Some(write) = write
                {
                    self.report_setting_save(address, setting, write, completions)
                } else {
                    Ok(Some(OwnerEvent::Store(
                        SessionStoreResult::ConfirmedSetting {
                            setting,
                            save: SettingSave::NothingToSave,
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

    fn report_setting_save(
        &self,
        address: OwnerAddress,
        setting: OwnerSetting,
        write: SessionStoreWrite,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve(address)?;
        let session_id = self.lane.session_id().clone();
        let event =
            move |save| OwnerEvent::Store(SessionStoreResult::ConfirmedSetting { setting, save });
        // A refused offer never entered the lane. A lost ticket reply can follow a commit.
        let ticket = match self.lane.offer(address.incarnation, write) {
            Ok(ticket) => ticket,
            Err(error) => {
                let store_error = match error {
                    SessionStoreOfferError::Stopped => "Stopped",
                    SessionStoreOfferError::Replaced => "Replaced",
                    SessionStoreOfferError::DispatchBusy { .. } => "DispatchBusy",
                    SessionStoreOfferError::EarlierOutcomeUnknown { .. } => "EarlierOutcomeUnknown",
                };
                warn_unsaved_choice(session_id, setting.kind, "not_saved", store_error);
                let reason = match error {
                    SessionStoreOfferError::EarlierOutcomeUnknown { .. } => {
                        SettingSaveRefusal::EarlierOutcomeUnknown
                    }
                    _ => SettingSaveRefusal::OfferRefused,
                };
                return Ok(Some(event(SettingSave::NotSaved(reason))));
            }
        };
        self.tasks.spawn(async move {
            let save = setting_save_receipt(session_id, setting.kind, ticket.settlement().await);
            completion.send(event(save));
        });
        Ok(None)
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

fn lock<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn operation_id(id: uuid::Uuid) -> Result<OperationId, OwnerTaskError> {
    OperationId::try_from(id.to_string()).map_err(|_| OwnerTaskError::ExecutorStopped)
}

fn restore_selections(
    record: &ProviderSessionRecord,
) -> std::collections::BTreeMap<
    ProviderSettingKind,
    provider_session_machines::session_setting_machine::SettingValueId,
> {
    use provider_session_machines::session_setting_machine::SettingValueId;
    let resume = &record.resume;
    [
        (ProviderSettingKind::Mode, &resume.requested_mode),
        (ProviderSettingKind::Model, &resume.requested_model),
        (ProviderSettingKind::Effort, &resume.requested_effort),
    ]
    .into_iter()
    .filter_map(|(kind, value)| Some((kind, SettingValueId(value.clone()?))))
    .collect()
}

fn setting_save_receipt(
    session_id: collaboration_protocol::SessionId,
    kind: ProviderSettingKind,
    receipt: Result<SessionStoreSettlement, SessionStoreWaitError>,
) -> SettingSave {
    let Err(error) = receipt else {
        return SettingSave::Saved;
    };
    use switchboard_session_store_contracts::SessionStoreError;
    let save = match &error {
        SessionStoreWaitError::Elapsed | SessionStoreWaitError::Stopped => {
            SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt)
        }
        SessionStoreWaitError::Store(SessionStoreError::CommitOutcomeUnknown) => {
            SettingSave::Unconfirmed(SettingSavePending::Database)
        }
        SessionStoreWaitError::EarlierOutcomeUnknown { .. } => {
            SettingSave::NotSaved(SettingSaveRefusal::EarlierOutcomeUnknown)
        }
        SessionStoreWaitError::Store(SessionStoreError::NotFound) => {
            SettingSave::NotSaved(SettingSaveRefusal::MissingRecord)
        }
        SessionStoreWaitError::Store(
            SessionStoreError::InvalidIdentity | SessionStoreError::InvalidRecord,
        ) => SettingSave::NotSaved(SettingSaveRefusal::DamagedRecord),
        SessionStoreWaitError::Store(
            SessionStoreError::TransitionConflict | SessionStoreError::SessionIdCollision,
        ) => SettingSave::NotSaved(SettingSaveRefusal::ChangedRecord),
    };
    let outcome = if matches!(save, SettingSave::Unconfirmed(_)) {
        "unconfirmed"
    } else {
        "not_saved"
    };
    let store_error = match error {
        SessionStoreWaitError::Store(kind) => format!("{kind:?}"),
        SessionStoreWaitError::Elapsed => "Elapsed".into(),
        SessionStoreWaitError::Stopped => "Stopped".into(),
        SessionStoreWaitError::EarlierOutcomeUnknown { .. } => "EarlierOutcomeUnknown".into(),
    };
    warn_unsaved_choice(session_id, kind, outcome, &store_error);
    save
}

fn warn_unsaved_choice(
    session_id: collaboration_protocol::SessionId,
    kind: ProviderSettingKind,
    outcome: &str,
    store_error: &str,
) {
    tracing::warn!(
        name: "session_choice_not_saved",
        session_id = %String::from(session_id),
        setting = kind.as_str(),
        outcome,
        store_error,
        "session_choice_not_saved"
    );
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

#[cfg(test)]
#[path = "session_owner_storage_test.rs"]
mod tests;
