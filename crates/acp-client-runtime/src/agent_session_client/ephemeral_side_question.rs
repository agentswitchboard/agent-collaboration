//! Connection-local routing for throwaway forks. Only the answer crosses this boundary.
use super::{
    AgentSessionClient, ProviderCommand, provider_lifecycle_requests::delete_ephemeral_fork,
};
use crate::AcpRequestPayloads;
use agent_client_protocol::schema::v1::{
    CancelNotification, ContentBlock, ForkSessionRequest, ForkSessionResponse, PromptRequest,
    RequestPermissionOutcome, RequestPermissionResponse, SessionId, SessionNotification,
    SessionUpdate, SetSessionModeRequest, TextContent,
};
use agent_client_protocol::{
    Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled, JsonRpcMessage as _,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use switchboard_harness_contracts::ForkOpening;
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason as Failure, SideQuestionRefusalReason as Refusal,
    SideQuestionReply as Reply,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Default, Clone)]
pub(super) struct EphemeralSideQuestionRegistry(
    Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
);
impl EphemeralSideQuestionRegistry {
    fn sender(&self, params: &serde_json::Value) -> Option<mpsc::UnboundedSender<String>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(params.get("sessionId")?.as_str()?)
            .cloned()
    }
    fn register(&self, id: String) -> Option<(Registration, mpsc::UnboundedReceiver<String>)> {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if map.contains_key(&id) {
            return None;
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        map.insert(id.clone(), sender);
        Some((
            Registration {
                registry: self.clone(),
                id,
            },
            receiver,
        ))
    }
}

struct Registration {
    registry: EphemeralSideQuestionRegistry,
    id: String,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.registry
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

pub(super) struct EphemeralSideQuestionHandler(pub(super) EphemeralSideQuestionRegistry);
impl HandleDispatchFrom<Agent> for EphemeralSideQuestionHandler {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        _connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        match message {
            Dispatch::Notification(note) if note.method() == "session/update" => {
                let Some(sender) = self.0.sender(note.params()) else {
                    return Ok(Handled::No {
                        message: Dispatch::Notification(note),
                        retry: false,
                    });
                };
                if let Ok(update) =
                    serde_json::from_value::<SessionNotification>(note.params().clone())
                    && let SessionUpdate::AgentMessageChunk(chunk) = update.update
                    && let ContentBlock::Text(text) = chunk.content
                {
                    let _ = sender.send(text.text);
                }
                Ok(Handled::Yes)
            }
            Dispatch::Request(request, responder) if self.0.sender(request.params()).is_some() => {
                let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
                responder.respond(serde_json::json!(declined))?;
                Ok(Handled::Yes)
            }
            message => Ok(Handled::No {
                message,
                retry: false,
            }),
        }
    }
    fn describe_chain(&self) -> impl std::fmt::Debug {
        "EphemeralSideQuestionHandler"
    }
}

const FAILED: Reply = Reply::Failed {
    reason: Failure::ProviderFailed,
};
const UNSUPPORTED: Reply = Reply::Refused {
    reason: Refusal::NotOfferedByAgent,
};
const PLAN: &str = "plan";

type CustodyHook =
    Box<dyn FnOnce(String) -> switchboard_harness_contracts::RequestFuture<'static, bool> + Send>;

pub struct EphemeralForkCustody {
    pub on_forked: CustodyHook,
    pub on_deleted: CustodyHook,
}

pub(super) struct SideQuestion {
    opening: ForkOpening,
    question: String,
    deadline: router_clock::ClockInstant,
    cancel: CancellationToken,
    clock: Arc<dyn router_clock::RuntimeClock>,
    custody: Option<EphemeralForkCustody>,
    reply: oneshot::Sender<Reply>,
}

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    pub async fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: Duration,
        cancel: CancellationToken,
        custody: Option<EphemeralForkCustody>,
    ) -> Reply {
        if !self.base_capabilities.supports_fork
            || !self.base_capabilities.supports_delete
            || opening.mode != PLAN
        {
            return UNSUPPORTED;
        }
        let deadline = self.clock.monotonic_now().after(timeout);
        let (reply, receive) = oneshot::channel();
        let work = SideQuestion {
            opening,
            question,
            deadline,
            cancel: cancel.clone(),
            clock: self.clock.clone(),
            custody,
            reply,
        };
        // Bound queue admission too. The connection's JoinSet keeps ownership of
        // any sent fork after the caller (and its concurrency slot) go away.
        tokio::select! {
            biased;
            () = cancel.cancelled() => Reply::Failed { reason: Failure::Cancelled },
            () = self.clock.sleep_until(deadline) => Reply::Failed { reason: Failure::TimedOut },
            answer = async {
                if self.commands.send(ProviderCommand::SideQuestion(Box::new(work))).await.is_err() {
                    return FAILED;
                }
                receive.await.unwrap_or(FAILED)
            } => answer,
        }
    }
}

impl SideQuestion {
    pub(super) async fn run(
        self,
        connection: &ConnectionTo<Agent>,
        registry: &EphemeralSideQuestionRegistry,
    ) {
        let Self {
            opening,
            question,
            deadline,
            cancel,
            clock,
            custody,
            mut reply,
        } = self;
        if reply.is_closed() || cancel.is_cancelled() || clock.monotonic_now() >= deadline {
            return;
        }
        let parent = opening.parent.0;
        let request = ForkSessionRequest::new(SessionId::new(parent.clone()), opening.setup.cwd)
            .mcp_servers(vec![]);
        let Ok(request) = request.to_untyped_message() else {
            return;
        };
        // Never drop an in-flight fork when the caller times out. Even a malformed
        // modes payload can carry a real child ID that needs deletion.
        let Ok(response) = connection.send_request(request).block_task().await else {
            return;
        };
        let Some(id) = response
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.trim().is_empty() && *id != parent)
        else {
            return;
        };
        let id = id.to_owned();
        let Some((_registration, chunks)) = registry.register(id.clone()) else {
            return;
        };
        let interrupted = async {
            tokio::select! {
                biased;
                () = cancel.cancelled() => (),
                () = clock.sleep_until(deadline) => (),
                () = reply.closed() => (),
            }
        };
        let cancel_child = || {
            let _ =
                connection.send_notification(CancelNotification::new(SessionId::new(id.clone())));
        };
        let (record, clear) = match custody {
            Some(hooks) => (Some(hooks.on_forked), Some(hooks.on_deleted)),
            None => (None, None),
        };
        let record = async {
            match record {
                Some(on_forked) => on_forked(id.clone()).await,
                None => true,
            }
        };
        let answer = {
            tokio::pin!(interrupted, record);
            let mut cancelled = false;
            let recorded = tokio::select! {
                biased;
                () = &mut interrupted => {
                    cancelled = true;
                    cancel_child();
                    record.await
                }
                recorded = &mut record => recorded,
            };
            let answer = if !recorded || cancelled {
                FAILED
            } else {
                tokio::select! {
                    biased;
                    () = &mut interrupted => {
                        cancelled = true;
                        cancel_child();
                        FAILED
                    }
                    result = prompt_in_plan_mode(connection, response, question, chunks) => result,
                }
            };
            let cleanup = async {
                if delete_ephemeral_fork(connection, &id).await
                    && let Some(on_deleted) = clear
                    && !on_deleted(id.clone()).await
                {
                    tracing::warn!("could not clear deleted ephemeral fork");
                }
            };
            tokio::pin!(cleanup);
            tokio::select! {
                biased;
                () = &mut interrupted, if !cancelled => {
                    cancel_child();
                    cleanup.await;
                }
                () = &mut cleanup => {}
            }
            answer
        };
        let _ = reply.send(answer);
    }
}

async fn prompt_in_plan_mode(
    connection: &ConnectionTo<Agent>,
    response: serde_json::Value,
    question: String,
    mut chunks: mpsc::UnboundedReceiver<String>,
) -> Reply {
    let Ok(child) = serde_json::from_value::<ForkSessionResponse>(response) else {
        return FAILED;
    };
    let Some(modes) = child.modes else {
        return UNSUPPORTED;
    };
    if !modes
        .available_modes
        .iter()
        .any(|mode| mode.id.0.as_ref() == PLAN)
    {
        return UNSUPPORTED;
    }
    if modes.current_mode_id.0.as_ref() != PLAN {
        let request = SetSessionModeRequest::new(child.session_id.clone(), PLAN.to_owned());
        if connection
            .send_request_to(Agent, request)
            .block_task()
            .await
            .is_err()
        {
            return FAILED;
        }
    }
    let prompt = PromptRequest::new(
        child.session_id,
        vec![ContentBlock::Text(TextContent::new(question))],
    );
    if connection
        .send_request_to(Agent, prompt)
        .block_task()
        .await
        .is_err()
    {
        return FAILED;
    }
    let mut text = String::new();
    while let Ok(chunk) = chunks.try_recv() {
        text.push_str(&chunk);
    }
    Reply::Answered { text }
}
