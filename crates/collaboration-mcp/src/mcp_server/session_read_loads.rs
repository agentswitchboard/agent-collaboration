//! The admitted load of a saved session on `/mcp/session` (`mac-cutover/DEL-15`; Lead decisions
//! G6, G8, G10).
//!
//! The read service admits a load in its one order: the local owner alone loads sessions bound
//! to no workspace, and with their own ticket loads that ticket's workspaces too; a ticket
//! alone never loads. An admitted load starts the session from its saved record through the
//! Router's conversation operations, under the caller's own operation id, requested and
//! approved by the verified local owner. A load query reads back that operation for any reader
//! admitted to the session. Every reply about the session passes the barrier of the authority
//! that admitted it.

use std::future::Future;
use std::pin::Pin;

use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationShowRequest, ConversationOperationSnapshot,
    OperationId, ProviderIdentity, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderRequestedPolicy, ProviderWorkingDirectory, SessionRef,
};
use collaboration_service::CollaborationApplication;
use switchboard_session_calls::{
    AuthorizedSessionEnding, LoadResponse, SessionCallResponse, SessionReadEnding,
    UnavailableReason,
};
use switchboard_session_payloads::{LoadBody, LoadQuery, LoadRequest, LoadState};
use switchboard_session_ports::{GuardedReply, VerifiedReadPrincipal};
use switchboard_session_read_service::{LoadAdmission, ReadConnection};
use workspace_ids::{SessionId, SessionOperationId, SessionReadAddress};

/// The saved record a load starts a session from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedLoad {
    pub target: SessionRef,
    pub working_directory: ProviderWorkingDirectory,
    pub requested_policy: ProviderRequestedPolicy,
}

/// Where the session endpoint finds a saved session's record, from the Router's assembly.
pub trait SavedSessionLoads: Send + Sync {
    fn saved_load<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> Pin<Box<dyn Future<Output = Option<SavedLoad>> + Send + 'call>>;
}

fn refused() -> LoadResponse {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

fn store_unavailable(address: &SessionReadAddress) -> LoadResponse {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Authorized {
            ending: AuthorizedSessionEnding::Unavailable {
                address: address.clone(),
                reason: UnavailableReason::StoreUnavailable,
            },
        },
    }
}

fn loaded(
    address: &SessionReadAddress,
    operation_id: SessionOperationId,
    state: LoadState,
) -> LoadResponse {
    SessionCallResponse::Ok {
        address: address.clone(),
        unreadable_waiting: None,
        waiting_prompts: Vec::new(),
        body: LoadBody {
            operation_id,
            state,
        },
    }
}

/// Where a load operation stands, or `None` when it ended without loading the session.
fn load_state(snapshot: &ConversationOperationSnapshot) -> Option<LoadState> {
    match (snapshot.stage, snapshot.effect) {
        (ProviderOperationStage::Terminal, ProviderOperationEffect::Applied) => {
            Some(LoadState::Loaded)
        }
        (ProviderOperationStage::Terminal, _) => None,
        (ProviderOperationStage::Admitted | ProviderOperationStage::MayHaveDispatched, _) => {
            Some(LoadState::Loading)
        }
    }
}

fn operation_id(session_operation: &SessionOperationId) -> Option<OperationId> {
    OperationId::try_from(session_operation.as_str().to_owned()).ok()
}

/// What a load needs besides the call itself.
pub(super) struct LoadContext<'serving> {
    pub(super) reader: &'serving ReadConnection,
    pub(super) loads: &'serving dyn SavedSessionLoads,
    pub(super) application: &'serving CollaborationApplication,
    pub(super) local_owner: &'serving ProviderIdentity,
}

/// Starts an admitted load of the saved session at `request.address`.
pub(super) async fn load(
    context: &LoadContext<'_>,
    principal: &VerifiedReadPrincipal,
    request: LoadRequest,
) -> GuardedReply<LoadResponse> {
    let admitted = match context
        .reader
        .admit_leased_load(principal, &request.address, request.side_lease_id.as_ref())
        .await
    {
        LoadAdmission::Ended(reply) => return reply,
        LoadAdmission::Admitted(admitted) => admitted,
    };
    let saved = context.loads.saved_load(&request.address.session_id).await;
    let submitted = match (saved, operation_id(&request.operation_id)) {
        (Some(saved), Some(operation_id)) => context
            .application
            .conversations()
            .conversation_load(ConversationLoadRequest {
                operation_id,
                target: saved.target,
                generation: None,
                working_directory: saved.working_directory,
                requested_by: context.local_owner.clone(),
                approver: context.local_owner.clone(),
                requested_policy: saved.requested_policy,
            })
            .await
            .ok()
            .and_then(|submission| load_state(&submission.operation)),
        _ => None,
    };
    let reply = match submitted {
        Some(state) => loaded(&request.address, request.operation_id, state),
        None => store_unavailable(&request.address),
    };
    GuardedReply::fenced(reply, admitted.barrier, refused())
}

/// Reads back the load operation `query.operation_id` names on the session at
/// `query.address`. An operation that is not a load of this session is the one refusal.
pub(super) async fn load_query(
    context: &LoadContext<'_>,
    principal: &VerifiedReadPrincipal,
    query: LoadQuery,
) -> GuardedReply<LoadResponse> {
    let admitted = match context
        .reader
        .admit_leased_load(principal, &query.address, query.side_lease_id.as_ref())
        .await
    {
        LoadAdmission::Ended(reply) => return reply,
        LoadAdmission::Admitted(admitted) => admitted,
    };
    let saved = context.loads.saved_load(&query.address.session_id).await;
    let snapshot = match operation_id(&query.operation_id) {
        Some(operation_id) => context
            .application
            .conversations()
            .operation_show(ConversationOperationShowRequest { operation_id })
            .await
            .ok(),
        None => None,
    };
    let reply = match (saved, snapshot) {
        (Some(saved), Some(snapshot))
            if snapshot.operation == ProviderOperationKind::ConversationLoad
                && snapshot.target.as_ref() == Some(&saved.target) =>
        {
            match load_state(&snapshot) {
                Some(state) => loaded(&query.address, query.operation_id, state),
                None => store_unavailable(&query.address),
            }
        }
        _ => refused(),
    };
    GuardedReply::fenced(reply, admitted.barrier, refused())
}
