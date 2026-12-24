//! ACP lifecycle requests that are not tied to a prompt turn.

use std::{collections::BTreeSet, path::PathBuf};

use agent_client_protocol::schema::v1::ListSessionsRequest;
use agent_client_protocol::{Agent, ConnectionTo};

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
use agent_client_protocol::schema::v1::{CloseSessionRequest, ForkSessionRequest, SessionId};
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId};

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    pub async fn fork_session(&self, opening: ForkOpening) -> ForkReply {
        if !self.base_capabilities.supports_fork {
            return ForkReply::Unsupported;
        }
        request_fork(&self.commands, opening).await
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
) {
    match command {
        ProviderCommand::List { cwd, reply } => {
            let _ = reply.send(list_provider_sessions(connection, cwd).await);
        }
        ProviderCommand::Fork(opening, mut reply, accepted) => {
            let result = fork(&connection, &config, *opening, &mut reply).await;
            // A ready response can be dropped with the outer clock deadline.
            if let ForkReply::Created(child) = result {
                if reply.send(ForkReply::Created(child.clone())).is_err() || accepted.await.is_err()
                {
                    discard(&connection, child.0).await;
                }
            } else {
                let _ = reply.send(result);
            }
        }
        ProviderCommand::Discard(id, reply) => {
            discard(&connection, id).await;
            let _ = reply.send(());
        }
        ProviderCommand::Private(cwd, reply) => {
            super::private_conversation::open(connection, cwd, reply, config.behavior.as_ref())
                .await
        }
    }
}
async fn discard(connection: &ConnectionTo<Agent>, id: String) {
    if connection
        .send_request_to(Agent, CloseSessionRequest::new(SessionId::new(id.clone())))
        .block_task()
        .await
        .is_err()
    {
        tracing::warn!(provider_session_id=%id,"unregistered fork may remain unloaded at provider");
    }
}
async fn fork(
    connection: &ConnectionTo<Agent>,
    config: &OwnerOpenConfiguration,
    opening: ForkOpening,
    reply: &mut tokio::sync::oneshot::Sender<ForkReply>,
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
    let Ok(response) = connection
        .send_request_to(Agent, request)
        .block_task()
        .await
    else {
        return ForkReply::Lost;
    };
    let id = response.session_id.0.to_string();
    if id == opening.parent.0 || id.is_empty() {
        return ForkReply::Lost;
    }
    if let Some(modes) = response.modes
        && modes.current_mode_id.0.as_ref() != opening.mode
    {
        let request = agent_client_protocol::schema::v1::SetSessionModeRequest::new(
            response.session_id,
            opening.mode,
        );
        let changed = tokio::select! {
            () = reply.closed() => false,
            result = connection.send_request_to(Agent, request).block_task() => result.is_ok(),
        };
        if !changed {
            discard(connection, id).await;
            return ForkReply::Lost;
        }
    }
    ForkReply::Created(HarnessSessionId(id))
}

async fn request_fork(
    commands: &tokio::sync::mpsc::Sender<ProviderCommand>,
    opening: ForkOpening,
) -> ForkReply {
    let (reply, receive) = tokio::sync::oneshot::channel();
    let (accept, accepted) = tokio::sync::oneshot::channel();
    if commands
        .send(ProviderCommand::Fork(Box::new(opening), reply, accepted))
        .await
        .is_err()
    {
        return ForkReply::Lost;
    }
    let result = receive.await.unwrap_or(ForkReply::Lost);
    let _ = accept.send(());
    result
}

#[cfg(test)]
#[path = "provider_lifecycle_requests_test.rs"]
mod tests;
