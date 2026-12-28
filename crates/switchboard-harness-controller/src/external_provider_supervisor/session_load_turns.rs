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
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex, PoisonError, Weak},
};
use tokio::sync::{Mutex, OwnedMutexGuard};

/// How a load ended, for whoever asked for one while it ran.
pub type SessionLoadEnd = Result<(), PromptSessionLoadFailure>;

/// Held for a whole load, with the confirmation of an account's worker.
pub struct SessionLoadTurn(OwnedMutexGuard<Option<SessionLoadEnd>>);

impl SessionLoadTurn {
    fn begin(mut turn: OwnedMutexGuard<Option<SessionLoadEnd>>) -> Self {
        *turn = None;
        Self(turn)
    }

    pub fn end(mut self, end: Option<SessionLoadEnd>) {
        *self.0 = end;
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

type Turn = Mutex<Option<SessionLoadEnd>>;

#[derive(Default)]
pub(crate) struct SessionLoadTurns {
    sessions: StdMutex<HashMap<SessionRef, Weak<Turn>>>,
}

impl SessionLoadTurns {
    fn of(&self, target: &SessionRef) -> Arc<Turn> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(turn) = sessions.get(target).and_then(Weak::upgrade) {
            return turn;
        }
        sessions.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::new(Mutex::new(None));
        sessions.insert(target.clone(), Arc::downgrade(&turn));
        turn
    }
}

impl ExternalProviderSupervisor {
    /// Waits until no other load of this session runs. For whoever only needs it loaded: a
    /// prompt, a message or a wake.
    pub async fn session_load_turn(&self, target: &SessionRef) -> SessionLoadTurn {
        SessionLoadTurn::begin(self.inner.session_load_turns.of(target).lock_owned().await)
    }

    /// For an explicit load or resume. While another load runs it is `None`, and the caller joins
    /// that one: [`Self::join_running_load`].
    pub(super) fn free_session_load_turn(&self, target: &SessionRef) -> Option<SessionLoadTurn> {
        self.inner
            .session_load_turns
            .of(target)
            .try_lock_owned()
            .ok()
            .map(SessionLoadTurn::begin)
    }

    /// An explicit load or resume that comes while another load of the session runs. It is on
    /// record at once, waits for that load and has its result. It never starts one itself.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn join_running_load(
        &self,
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
            let end = {
                let turn = backend.inner.session_load_turns.of(&target);
                turn.lock_owned().await.clone()
            };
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
