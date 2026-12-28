//! One load of a session at a time. Between the first check and the moment the session's owner
//! says that it loads, a second load would be refused as "already being loaded".

use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationSubmission, ExternalProviderSupervisor, OperationId, PreparedOperation,
    PromptSessionLoadFailure, ProviderOperationCompletion, ProviderOperationEffect,
    ProviderOperationKind, admitted_submission, existing_submission, failure,
    provider_admission_policy::{AdmissionClass, AdmissionMode},
    unavailable_failure,
};
use collaboration_protocol::{ProviderHistoryAvailability, SessionRef};
use provider_session_machines::session_lifecycle_machine::RestoreVia;
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError},
};
use tokio::sync::watch;

/// How a load ended, for whoever asked for one while it ran.
pub type SessionLoadEnd = Result<(), PromptSessionLoadFailure>;

/// Held for a whole load, with the confirmation of an account's worker. It is over when this is
/// dropped.
pub struct SessionLoadTurn {
    turns: SessionLoadTurns,
    target: SessionRef,
    end: watch::Sender<Option<SessionLoadEnd>>,
}

impl SessionLoadTurn {
    pub fn end(self, end: Option<SessionLoadEnd>) {
        self.end.send_replace(end);
    }
}

impl Drop for SessionLoadTurn {
    fn drop(&mut self) {
        // Before its waiters are told, which is when the sender goes: whoever comes from here on
        // finds no load running.
        self.turns.running().remove(&self.target);
    }
}

/// One load that another one holds. It keeps how exactly that load ends, however late it is asked.
pub(super) struct RunningLoad(watch::Receiver<Option<SessionLoadEnd>>);

impl RunningLoad {
    async fn ended(mut self) -> Option<SessionLoadEnd> {
        while self.0.changed().await.is_ok() {}
        self.0.borrow().clone()
    }
}

/// The end of an explicit load. `None` when it does not say whether the session is loaded.
pub(super) fn end_of(completion: &ProviderOperationCompletion) -> Option<SessionLoadEnd> {
    match completion {
        ProviderOperationCompletion::Success { .. } => Some(Ok(())),
        ProviderOperationCompletion::Failure(failed)
        | ProviderOperationCompletion::PromptStartFailed {
            failure: failed, ..
        }
        | ProviderOperationCompletion::DispatchMarkNotWritten(failed)
        | ProviderOperationCompletion::FailureWithSession {
            failure: failed, ..
        } => Some(Err(PromptSessionLoadFailure {
            kind: failed.kind,
            reason: String::from(failed.message.clone()),
        })),
        ProviderOperationCompletion::Owned { result, .. } => Some(match result {
            Ok(_) => Ok(()),
            Err(failed) => Err(PromptSessionLoadFailure {
                kind: failed.kind,
                reason: String::from(failed.message.clone()),
            }),
        }),
    }
}

/// The loads that run, one for a session.
#[derive(Clone, Default)]
pub(crate) struct SessionLoadTurns {
    running: Arc<StdMutex<HashMap<SessionRef, watch::Receiver<Option<SessionLoadEnd>>>>>,
}

impl SessionLoadTurns {
    fn running(
        &self,
    ) -> MutexGuard<'_, HashMap<SessionRef, watch::Receiver<Option<SessionLoadEnd>>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The turn, or the load that has it: decided in one step.
    fn begin(&self, target: &SessionRef) -> Result<SessionLoadTurn, RunningLoad> {
        match self.running().entry(target.clone()) {
            Entry::Occupied(running) => Err(RunningLoad(running.get().clone())),
            Entry::Vacant(free) => {
                let (end, running) = watch::channel(None);
                free.insert(running);
                Ok(SessionLoadTurn {
                    turns: self.clone(),
                    target: target.clone(),
                    end,
                })
            }
        }
    }

    async fn wait_and_begin(&self, target: &SessionRef) -> SessionLoadTurn {
        loop {
            match self.begin(target) {
                Ok(turn) => return turn,
                Err(running) => drop(running.ended().await),
            }
        }
    }
}

impl ExternalProviderSupervisor {
    /// Waits until no other load of this session runs. For whoever only needs it loaded: a
    /// prompt, a message or a wake.
    pub async fn session_load_turn(&self, target: &SessionRef) -> SessionLoadTurn {
        self.inner.session_load_turns.wait_and_begin(target).await
    }

    /// For an explicit load or resume. While another load runs, the caller joins that one:
    /// [`Self::join_running_load`].
    pub(super) fn free_session_load_turn(
        &self,
        target: &SessionRef,
    ) -> Result<SessionLoadTurn, RunningLoad> {
        self.inner.session_load_turns.begin(target)
    }

    /// An explicit load or resume that comes while another load of the session runs. It is on
    /// record at once, waits for that load and has its result. It never starts one itself.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn join_running_load(
        &self,
        running: RunningLoad,
        operation: OperationId,
        target: SessionRef,
        via: RestoreVia,
    ) -> Result<ConversationOperationSubmission, ConversationOperationFailure> {
        let kind = match via {
            RestoreVia::Load => ProviderOperationKind::ConversationLoad,
            RestoreVia::Resume => ProviderOperationKind::ConversationResume,
        };
        let binding = self
            .endpoint_identity(&target.endpoint, &operation)?
            .identity
            .clone();
        // It sends nothing, so it is in no prompt's way.
        let mode = AdmissionMode {
            loads_session: true,
            ..AdmissionMode::deferred(AdmissionClass::OwnerPlaced)
        };
        let deadline = self.admission_deadline();
        let prepared = self
            .admit_operation(
                deadline,
                operation.clone(),
                kind,
                binding,
                Some(&target),
                mode,
            )
            .await?;
        let (snapshot, live) = match prepared {
            PreparedOperation::Existing(existing) => return Ok(existing_submission(existing)),
            PreparedOperation::Admitted { snapshot, live } => (snapshot, live),
        };
        let backend = self.clone();
        self.spawn_operation(operation.clone(), live, async move {
            let end = running.ended().await;
            match backend.joined_load_end(&operation, &target, via, end).await {
                Ok(settlement) => ProviderOperationCompletion::Success {
                    settlement,
                    target: Some(target),
                    session_record: None,
                },
                Err(failed) => ProviderOperationCompletion::Failure(failed),
            }
        });
        Ok(admitted_submission(snapshot))
    }

    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    async fn joined_load_end(
        &self,
        operation: &OperationId,
        target: &SessionRef,
        via: RestoreVia,
        end: Option<SessionLoadEnd>,
    ) -> Result<ConversationOperationSettlement, ConversationOperationFailure> {
        let kind = match via {
            RestoreVia::Load => ProviderOperationKind::ConversationLoad,
            RestoreVia::Resume => ProviderOperationKind::ConversationResume,
        };
        // A close during the load is the truer reason.
        self.require_registered_target(self.admission_deadline(), operation, target, kind)
            .await?;
        if !self.session_is_live(target) {
            let refused = end
                .and_then(Result::err)
                .unwrap_or_else(|| PromptSessionLoadFailure {
                    kind: ConversationOperationFailureKind::Unavailable,
                    reason: "another load of this session ran, and the session is not loaded after it; load it again".to_owned(),
                });
            return Err(failure(
                refused.kind,
                ConversationOperationFailureStage::Dispatch,
                ProviderOperationEffect::None,
                &refused.reason,
                operation.clone(),
                Some(target.clone()),
            ));
        }
        let effective_settings = super::provider_settings_control::of_loaded_session(self, target)
            .await
            .ok_or_else(|| unavailable_failure(operation.clone(), Some(target.clone())))?;
        let target = target.clone();
        Ok(match via {
            RestoreVia::Load => ConversationOperationSettlement::Loaded {
                target,
                effective_settings,
            },
            RestoreVia::Resume => ConversationOperationSettlement::Resumed {
                target,
                effective_settings,
                history: ProviderHistoryAvailability::HistoryUnavailable,
            },
        })
    }
}

#[cfg(test)]
#[path = "session_load_turns_test.rs"]
mod tests;
