//! No owner route, token or hub is installed. The permission dispatcher cancels
//! requests outside a live owner scope. Only a provider with disabled persistence
//! and an explicit read-only mode may receive a question.
use super::{AcpRequestPayloads, AgentSessionClient, ProviderCommand};
use agent_client_protocol::schema::v1::{
    CloseSessionRequest, ContentBlock, NewSessionRequest, PromptRequest, SessionNotification,
    SessionUpdate, SetSessionModeRequest, StopReason,
};
use agent_client_protocol::{Agent, ConnectionTo, Dispatch, SessionMessage};
use std::path::PathBuf;
use switchboard_harness_contracts::PrivateConversation;
use tokio::sync::{mpsc, oneshot};

struct Conversation(mpsc::Sender<(String, oneshot::Sender<Option<String>>)>);
impl PrivateConversation for Conversation {
    fn question(
        &mut self,
        text: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + '_>> {
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            self.0.send((text, send)).await.ok()?;
            receive.await.ok()?
        })
    }
}

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    pub async fn private_conversation(&self, cwd: PathBuf) -> Option<Box<dyn PrivateConversation>> {
        if !self.base_capabilities.supports_close
            || self.provider_behavior.private_session_meta().is_none()
        {
            return None;
        }
        let (send, receive) = oneshot::channel();
        self.commands
            .send(ProviderCommand::Private(cwd, send))
            .await
            .ok()?;
        receive.await.ok()
    }
}

pub(super) async fn open(
    connection: ConnectionTo<Agent>,
    cwd: PathBuf,
    reply: oneshot::Sender<Box<dyn PrivateConversation>>,
    behavior: &dyn crate::ProviderBehavior,
) {
    let Some(metadata) = behavior.private_session_meta() else {
        return;
    };
    let auto = behavior.auto_permission_mode();
    let mut request = NewSessionRequest::new(cwd);
    request.meta = Some(metadata);
    let _ = connection
        .build_session_from(request)
        .block_task()
        .run_until(async |mut sdk| {
            let id = sdk.session_id().clone();
            let conn = sdk.connection().clone();
            let advertised: Vec<_> = sdk
                .response()
                .modes
                .iter()
                .flat_map(|modes| modes.available_modes.iter())
                .map(|mode| mode.id.0.to_string())
                .collect();
            let mode =
                ["read-only", "plan"].into_iter().find_map(
                    |name| match crate::plan_permission_mode(
                        crate::RequestedPermissionMode::AgentMode(name.into()),
                        &advertised,
                        auto,
                    ) {
                        Ok(crate::PermissionModePlan::Set { mode, .. }) => Some(mode),
                        _ => None,
                    },
                );
            if let Some(mode) = mode
                && conn
                    .send_request_to(Agent, SetSessionModeRequest::new(id.clone(), mode))
                    .block_task()
                    .await
                    .is_ok()
            {
                let (send, mut receive) = mpsc::channel(1);
                if reply.send(Box::new(Conversation(send))).is_ok() {
                    while let Some((text, mut result)) = receive.recv().await {
                        let answer = tokio::select! {
                            ()=result.closed()=>break,
                            answer=ask(&mut sdk,text)=>answer,
                        };
                        let failed = answer.is_none();
                        if result.send(answer).is_err() || failed {
                            break;
                        }
                    }
                }
            }
            let _ = conn
                .send_request_to(Agent, CloseSessionRequest::new(id))
                .block_task()
                .await;
            Ok(())
        })
        .await;
}

async fn ask(
    sdk: &mut agent_client_protocol::ActiveSession<'_, Agent>,
    text: String,
) -> Option<String> {
    let request = PromptRequest::new(sdk.session_id().clone(), vec![ContentBlock::from(text)]);
    let conn = sdk.connection().clone();
    let prompt = conn.send_request_to(Agent, request).block_task();
    tokio::pin!(prompt);
    let mut output = String::new();
    loop {
        tokio::select! {
            biased;
            update=sdk.read_update()=>{
                let Ok(SessionMessage::SessionMessage(Dispatch::Notification(notification)))=update else{return None};
                if notification.method()!="session/update"{continue}
                let event=serde_json::from_value::<SessionNotification>(notification.params().clone()).ok()?;
                if let SessionUpdate::AgentMessageChunk(chunk)=event.update && let ContentBlock::Text(block)=chunk.content{
                    append_answer(&mut output,&block.text)?;
                }
            }
            answer=&mut prompt=>return (answer.ok()?.stop_reason==StopReason::EndTurn).then_some(output)
        }
    }
}

fn append_answer(output: &mut String, chunk: &str) -> Option<()> {
    if chunk.len() > (128 * 1024_usize).saturating_sub(output.len()) {
        return None;
    }
    output.push_str(chunk);
    Some(())
}

#[cfg(test)]
#[path = "private_conversation_test.rs"]
mod tests;
