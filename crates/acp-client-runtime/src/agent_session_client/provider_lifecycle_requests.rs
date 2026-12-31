//! ACP lifecycle requests that are not tied to a prompt turn.

use std::{collections::BTreeSet, path::PathBuf};

use agent_client_protocol::schema::v1::ListSessionsRequest;
use agent_client_protocol::{Agent, ConnectionTo, JsonRpcMessage as _, UntypedMessage};

use super::{ExternalProviderRuntimeError, ProviderSessionSummary, acp_operation_error};

pub(super) async fn list_provider_sessions(
    connection: ConnectionTo<Agent>,
    cwd: Option<PathBuf>,
) -> Result<Vec<ProviderSessionSummary>, ExternalProviderRuntimeError> {
    let mut sessions = Vec::new();
    let mut cursor = None::<String>;
    let mut seen_cursors = BTreeSet::new();
    loop {
        let request = ListSessionsRequest::new()
            .cwd(cwd.clone())
            .cursor(cursor.clone());
        let response = connection
            .send_request_to(Agent, request)
            .block_task()
            .await
            .map_err(acp_operation_error)?;
        sessions.extend(
            response
                .sessions
                .into_iter()
                .map(|session| ProviderSessionSummary {
                    provider_session_id: session.session_id.0.to_string(),
                    cwd: session.cwd,
                    title: session.title,
                    updated_at: session.updated_at,
                }),
        );
        let Some(next_cursor) = response.next_cursor else {
            return Ok(sessions);
        };
        if !seen_cursors.insert(next_cursor.clone()) || seen_cursors.len() > 128 {
            return Err(ExternalProviderRuntimeError::Operation(
                "provider session list pagination did not terminate".to_owned(),
            ));
        }
        cursor = Some(next_cursor);
    }
}

use super::{AcpRequestPayloads, AgentSessionClient, ProviderCommand};
use crate::owner_session_open::OwnerOpenConfiguration;
use crate::owner_wire::WriterReplySignals;
use agent_client_protocol::schema::v1::{
    CloseSessionRequest, ForkSessionRequest, ForkSessionResponse, SessionId, SetSessionModeRequest,
};
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId};

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    pub async fn fork_session(&self, opening: ForkOpening) -> ForkReply {
        if !self.base_capabilities.supports_fork {
            return ForkReply::Unsupported;
        }
        request_fork(&self.commands, opening).await
    }

    pub async fn delete_session_transcript(&self, id: String) -> bool {
        if !self.base_capabilities.supports_delete || id.trim().is_empty() {
            return false;
        }
        let (reply, receive) = tokio::sync::oneshot::channel();
        self.commands
            .send(ProviderCommand::DeleteSession(id, reply))
            .await
            .is_ok()
            && receive.await.unwrap_or(false)
    }

    pub async fn discard_fork(&self, id: String) {
        let (reply, receive) = tokio::sync::oneshot::channel();
        if self
            .commands
            .send(ProviderCommand::Discard(id, reply))
            .await
            .is_ok()
        {
            let _ = receive.await;
        }
    }
}
pub(super) async fn serve(
    command: ProviderCommand,
    connection: ConnectionTo<Agent>,
    config: OwnerOpenConfiguration,
    reply_signals: &WriterReplySignals,
    registry: super::ephemeral_side_question::EphemeralSideQuestionRegistry,
) {
    match command {
        ProviderCommand::SideQuestion(question) => question.run(&connection, &registry).await,
        ProviderCommand::DeleteSession(id, reply) => {
            let _ = reply.send(delete_ephemeral_fork(&connection, &id).await);
        }
        ProviderCommand::List { cwd, reply } => {
            let _ = reply.send(list_provider_sessions(connection, cwd).await);
        }
        ProviderCommand::Fork(opening, reply) => {
            let result = fork(&connection, &config, *opening, reply_signals).await;
            let _ = reply.send(result);
        }
        ProviderCommand::Discard(id, reply) => {
            discard(&connection, id).await;
            let _ = reply.send(());
        }
    }
}
pub(super) async fn delete_ephemeral_fork(connection: &ConnectionTo<Agent>, id: &str) -> bool {
    let Ok(request) = UntypedMessage::new("session/delete", serde_json::json!({"sessionId": id}))
    else {
        tracing::warn!("could not encode ephemeral fork deletion");
        return false;
    };
    if connection.send_request(request).block_task().await.is_err() {
        tracing::warn!("agent did not confirm ephemeral fork deletion");
        return false;
    }
    true
}

pub(super) async fn discard(connection: &ConnectionTo<Agent>, id: String) {
    if connection
        .send_request_to(Agent, CloseSessionRequest::new(SessionId::new(id)))
        .block_task()
        .await
        .is_err()
    {
        tracing::warn!("agent did not confirm closing the unregistered fork");
    }
}
fn fork_error(
    error: &agent_client_protocol::Error,
    method: &'static str,
    reply_signals: &WriterReplySignals,
    incoming_closed: bool,
) -> ForkReply {
    let cause = crate::provider_client_contract::sanitized_acp_error(error, method, "fork");
    if reply_signals.reply_lost(incoming_closed, error) {
        tracing::warn!(%cause, "fork connection ended before the reply");
        ForkReply::Lost
    } else {
        tracing::warn!(%cause, "agent refused the fork");
        ForkReply::Refused
    }
}

fn set_cut(request: &mut ForkSessionRequest, message: Option<String>) {
    if let Some(id) = message {
        request.meta.get_or_insert_with(Default::default).insert(
            "jetbrains".into(),
            serde_json::json!({"air":{"fork":{"version":1,"messageId":id}}}),
        );
    }
}
async fn fork(
    connection: &ConnectionTo<Agent>,
    config: &OwnerOpenConfiguration,
    opening: ForkOpening,
    reply_signals: &WriterReplySignals,
) -> ForkReply {
    let setup = opening.setup;
    let folders = crate::session_start_folders::session_start_folders(
        setup.scratch_folder.as_deref(),
        &setup.work_roots,
        config.behavior.as_ref(),
        config.capabilities.supports_additional_directories,
    );
    let mut request = ForkSessionRequest::new(SessionId::new(opening.parent.0.clone()), setup.cwd)
        .mcp_servers(config.mcp_servers_for_session(setup.mcp_session_auth.as_ref()))
        .additional_directories(folders.additional_directories);
    request.meta = folders.meta;
    set_cut(&mut request, opening.cut_message_id);
    // Keep RPC errors separate from a success whose child we cannot identify.
    let Ok(request) = request.to_untyped_message() else {
        tracing::warn!("fork request could not be encoded");
        return ForkReply::NotAsked;
    };
    let classify_error = |error: &agent_client_protocol::Error, method: &'static str| {
        fork_error(
            error,
            method,
            reply_signals,
            connection.is_incoming_closed(),
        )
    };
    let response = match connection.send_request(request).block_task().await {
        Ok(response) => response,
        Err(error) => return classify_error(&error, "session/fork"),
    };
    let Ok(response) = serde_json::from_value::<ForkSessionResponse>(response) else {
        tracing::warn!("agent returned an unreadable fork result");
        return ForkReply::Lost;
    };
    let id = response.session_id.0.to_string();
    if id == opening.parent.0 || id.is_empty() {
        tracing::warn!("fork reply contained an empty or unchanged session id");
        return ForkReply::Lost;
    }
    let mode = apply_fork_mode(
        &response,
        &opening.mode,
        config.behavior.auto_permission_mode(),
        |request| async move {
            connection
                .send_request_to(Agent, request)
                .block_task()
                .await
                .map(|_| ())
                .map_err(|error| classify_error(&error, "session/set_mode"))
        },
    )
    .await;
    if let Err(outcome) = mode {
        discard(connection, id).await;
        return outcome;
    }
    ForkReply::Created(HarnessSessionId(id))
}

async fn apply_fork_mode<F: Future<Output = Result<(), ForkReply>> + Send>(
    response: &ForkSessionResponse,
    requested: &str,
    auto: crate::AutoPermissionMode,
    mut set: impl FnMut(SetSessionModeRequest) -> F,
) -> Result<(), ForkReply> {
    let Some(modes) = &response.modes else {
        // An agent may return only the child ID. The first load reapplies the bounded mode through restore_setting_plan.
        return Ok(());
    };
    let advertised: Vec<_> = modes
        .available_modes
        .iter()
        .map(|mode| mode.id.0.to_string())
        .collect();
    let Ok(crate::PermissionModePlan::Set {
        mode,
        accepted_fallback,
        ..
    }) = crate::plan_permission_mode(
        crate::RequestedPermissionMode::from_request(Some(requested)),
        &advertised,
        auto,
    )
    else {
        return Err(ForkReply::Refused);
    };
    if modes.current_mode_id.0.as_ref() == mode {
        return Ok(());
    }
    let request = |mode: String| SetSessionModeRequest::new(response.session_id.clone(), mode);
    match (set(request(mode)).await, accepted_fallback) {
        (Err(ForkReply::Refused), Some(fallback)) => set(request(fallback)).await,
        (result, _) => result,
    }
}

async fn request_fork(
    commands: &tokio::sync::mpsc::Sender<ProviderCommand>,
    opening: ForkOpening,
) -> ForkReply {
    let (reply, receive) = tokio::sync::oneshot::channel();
    if commands
        .send(ProviderCommand::Fork(Box::new(opening), reply))
        .await
        .is_err()
    {
        tracing::warn!("fork was not sent because the connection task is closed");
        return ForkReply::NotAsked;
    }
    receive.await.unwrap_or_else(|_| {
        tracing::warn!("connection task ended without a fork reply");
        ForkReply::Lost
    })
}

#[cfg(test)]
#[path = "provider_lifecycle_requests_test.rs"]
mod tests;
