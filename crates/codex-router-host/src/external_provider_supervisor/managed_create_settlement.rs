//! Settles a managed create onto its account, and answers the create
//! operation when that fails.
use super::{ProviderOperationCompletion, failure, managed_doors::ManagedCreateTicket};
use collaboration_protocol::{
    ConversationOperationFailureKind, ConversationOperationFailureStage, OperationId,
    ProviderOperationEffect, SessionRef,
};
use switchboard_session_store_contracts::ProviderSessionRecord;

pub(super) struct ManagedCreate {
    pub(super) store: std::sync::Arc<dyn super::SessionStore>,
    pub(super) topology: std::sync::Arc<super::managed_doors::ManagedEndpointTopology>,
    pub(super) ticket: ManagedCreateTicket,
}
impl switchboard_harness_controller::external_provider_supervisor::account_doors::CreateSeatTicket
    for ManagedCreate
{
    fn place_created(
        &self,
    ) -> switchboard_harness_controller::session_authority::PlaceCreatedSession {
        let (topology, placement) = (self.topology.clone(), self.ticket.placement());
        std::sync::Arc::new(move |name| {
            let session = topology
                .session_named(name)
                .map_err(|error| error.to_string())?;
            placement
                .upgrade()
                .ok_or_else(|| "the create ended before its session was named".to_owned())?
                .place(&session)
                .map_err(|error| error.to_string())
        })
    }
    fn settle_created_session(
        self: Box<Self>,
        operation: OperationId,
        registered: bool,
        completion: ProviderOperationCompletion,
    ) -> futures_util::future::BoxFuture<'static, ProviderOperationCompletion> {
        Box::pin(async move {
            let Some(record) = created_record(&completion) else {
                // Dropped with its ticket, the session the agent named loses its place again.
                return completion;
            };
            let target = record.target.clone();
            let harness = self.topology.harness().display_name();
            match pin(*self, registered, &record).await {
                Ok(()) => completion,
                Err(reason) => {
                    tracing::warn!(%reason, harness, "a created session could not be placed on its account");
                    unpinned(completion, operation, &target, harness, &reason)
                }
            }
        })
    }
}

/// The session a create left behind, whether or not all its settings applied.
fn created_record(completion: &ProviderOperationCompletion) -> Option<ProviderSessionRecord> {
    match completion {
        ProviderOperationCompletion::Success {
            session_record: Some(record),
            ..
        }
        | ProviderOperationCompletion::FailureWithSession {
            session_record: record,
            ..
        } => Some(record.as_ref().clone()),
        ProviderOperationCompletion::Success {
            session_record: None,
            ..
        }
        | ProviderOperationCompletion::DispatchMarkNotWritten(_)
        | ProviderOperationCompletion::Failure(_)
        | ProviderOperationCompletion::PromptStartFailed { .. }
        | ProviderOperationCompletion::Owned { .. } => None,
    }
}

async fn pin(
    inner: ManagedCreate,
    registered: bool,
    record: &ProviderSessionRecord,
) -> Result<(), String> {
    // A Central-registered create already wrote its record; any other is written
    // now so the pin has a row, and the operation's settlement writes it again.
    if !registered {
        // The session has its place already, and its account is in this first insert.
        let mut store = inner.store.lock().await;
        store
            .record_session(record)
            .await
            .map_err(|error| error.to_string())?;
    }
    let session = inner
        .topology
        .session(&record.target)
        .map_err(|error| error.to_string())?;
    inner
        .ticket
        .settle(&session)
        .await
        .map_err(|error| error.to_string())
}

/// A created session that could not be placed stays recorded, and its create fails.
fn unpinned(
    completion: ProviderOperationCompletion,
    operation: OperationId,
    target: &SessionRef,
    harness: &str,
    reason: &str,
) -> ProviderOperationCompletion {
    match completion {
        ProviderOperationCompletion::Success {
            session_record: Some(session_record),
            ..
        }
        | ProviderOperationCompletion::FailureWithSession { session_record, .. } => {
            ProviderOperationCompletion::FailureWithSession {
                failure: failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Settlement,
                    ProviderOperationEffect::Applied,
                    &format!(
                        "the session was created but could not be placed on its {harness} account: {reason}"
                    ),
                    operation,
                    Some(target.clone()),
                ),
                session_record,
            }
        }
        other @ (ProviderOperationCompletion::Success { .. }
        | ProviderOperationCompletion::DispatchMarkNotWritten(_)
        | ProviderOperationCompletion::Failure(_)
        | ProviderOperationCompletion::PromptStartFailed { .. }
        | ProviderOperationCompletion::Owned { .. }) => other,
    }
}
