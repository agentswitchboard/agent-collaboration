//! Loads the session of a prompt through the loader that messages and wakes use.
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ProviderSessionLoadRejection, closed_restore_reason,
        ensure_provider_session_loaded,
    },
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::{ConversationOperationFailureKind, SessionRef};
use futures_util::future::BoxFuture;
use std::sync::{Arc, Weak};
use switchboard_harness_controller::external_provider_supervisor::{
    PromptSessionLoadFailure, PromptSessionLoader,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

pub(crate) struct SavedSessionPromptLoader {
    /// The supervisor holds this loader, so the loader does not hold it back.
    supervisor: Weak<ExternalProviderSupervisor>,
    store: Arc<Mutex<ProviderOperationStore>>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
}

impl SavedSessionPromptLoader {
    pub(crate) fn install(
        supervisor: &Arc<ExternalProviderSupervisor>,
        store: Arc<Mutex<ProviderOperationStore>>,
        ownership: Arc<dyn LiveSessionOwnershipCheck>,
    ) {
        supervisor.install_prompt_session_loader(Arc::new(Self {
            supervisor: Arc::downgrade(supervisor),
            store,
            ownership,
        }));
    }
}

impl PromptSessionLoader for SavedSessionPromptLoader {
    fn load(&self, target: SessionRef) -> BoxFuture<'static, Result<(), PromptSessionLoadFailure>> {
        let supervisor = self.supervisor.upgrade();
        let store = Arc::clone(&self.store);
        let ownership = Arc::clone(&self.ownership);
        Box::pin(async move {
            let Some(supervisor) = supervisor else {
                return Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    "the Router is stopping",
                ));
            };
            load_result(
                ensure_provider_session_loaded(
                    &supervisor,
                    &store,
                    ownership.as_ref(),
                    &target,
                    LoadPolicy::MayLoad,
                )
                .await,
            )
        })
    }
}

pub(crate) fn load_result(
    outcome: ProviderSessionLoadOutcome,
) -> Result<(), PromptSessionLoadFailure> {
    use ConversationOperationFailureKind as Kind;
    Err(match outcome {
        ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => {
            return Ok(());
        }
        ProviderSessionLoadOutcome::NotLoaded => {
            failure(Kind::Unavailable, "the session could not be loaded")
        }
        ProviderSessionLoadOutcome::UnsupportedLoad => failure(
            Kind::UnsupportedCapability,
            "this session's program cannot load a saved session",
        ),
        ProviderSessionLoadOutcome::MissingRecord => {
            failure(Kind::NotFound, "provider session record is missing")
        }
        ProviderSessionLoadOutcome::LiveElsewhere => {
            failure(Kind::Unavailable, "session is live elsewhere")
        }
        ProviderSessionLoadOutcome::Rejected { reason, .. } => failure(
            match reason {
                ProviderSessionLoadRejection::SessionNotFound { .. } => {
                    Kind::ProviderSessionNotFound
                }
                ProviderSessionLoadRejection::ProviderRejected { .. } => Kind::Unavailable,
            },
            reason.safe_detail(),
        ),
        ProviderSessionLoadOutcome::Unavailable { reason, .. } => {
            failure(Kind::Unavailable, reason)
        }
        ProviderSessionLoadOutcome::ClosedWhileLoading { phase } => {
            failure(Kind::Unavailable, closed_restore_reason(phase))
        }
    })
}

fn failure(
    kind: ConversationOperationFailureKind,
    reason: impl Into<String>,
) -> PromptSessionLoadFailure {
    PromptSessionLoadFailure {
        kind,
        reason: reason.into(),
    }
}

#[cfg(test)]
#[path = "prompt_session_loader_test.rs"]
mod tests;
