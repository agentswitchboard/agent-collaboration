//! Receive only calls for the current enrollment. Host supplies the harness handles.
use crate::{ProviderSessionRegistration, remote_prompt_state::TargetPrompts};
use central_link_protocol::session_remote_ops_rpc::Envelope;
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    session_create_rpc::CreateSessionTarget,
    session_remote_ops_rpc::{
        ControlSessionReply, ExecutePromptSessionReply, ReadPromptPartReply, StagePromptPartReply,
    },
};
use collaboration_protocol::{
    ConversationBindingIdentity, ConversationOperationFailure, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationPromptRequest, MessageText, OperationId,
    ProviderPromptStopReason, SessionRef,
};
use std::{
    pin::Pin,
    sync::{Arc, OnceLock},
};
use switchboard_message_system::{
    RegisteredWorkLink, remote_session_ops_port::RemoteSessionOpsPort,
};
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(super) fn stop_label(stop_reason: ProviderPromptStopReason) -> String {
    match stop_reason {
        ProviderPromptStopReason::EndTurn => "endTurn".into(),
        ProviderPromptStopReason::MaxTokens => "maxTokens".into(),
        ProviderPromptStopReason::MaxTurnRequests => "maxTurnRequests".into(),
        ProviderPromptStopReason::Cancelled => "cancelled".into(),
        ProviderPromptStopReason::Refusal => "refusal".into(),
        ProviderPromptStopReason::Unknown(value) => value,
    }
}

#[path = "remote_reply_log.rs"]
mod remote_reply_log;
pub use remote_reply_log::RemoteReplyLogPort;
pub type RuntimeFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub enum NativeAnswer {
    Completed {
        text: Option<MessageText>,
        turn: Option<String>,
    },
    LimitExceeded,
    Failed(String),
    Unknown,
}

pub trait RemoteHarnessPort: Send + Sync {
    fn retire(&self, target: SessionRef) -> RuntimeFuture<'_, ()>;
    fn close_reversible(&self, target: SessionRef) -> RuntimeFuture<'_, ()>;
    fn reopen(&self, target: SessionRef) -> RuntimeFuture<'_, ()>;
    fn load(&self, target: SessionRef) -> RuntimeFuture<'_, Result<(), String>>;
    fn submit(
        &self,
        request: ConversationPromptRequest,
    ) -> RuntimeFuture<'_, Result<ConversationOperationSubmission, ConversationOperationFailure>>;
    fn wait(
        &self,
        operation: OperationId,
    ) -> RuntimeFuture<'_, Result<ConversationOperationWaitOutput, ConversationOperationFailure>>;
    fn native_binding(&self, target: &SessionRef) -> Option<ConversationBindingIdentity>;
    fn native_prompt(
        &self,
        target: SessionRef,
        text: MessageText,
        effort: Option<String>,
    ) -> RuntimeFuture<'_, NativeAnswer>;
}

#[derive(Clone)]
pub struct RemoteSessionRuntime {
    pub(super) reply_log: Option<Arc<dyn RemoteReplyLogPort>>,
    registration: Arc<OnceLock<ProviderSessionRegistration>>,
    pub(super) harness: Arc<dyn RemoteHarnessPort>,
    pub(super) tasks: TaskTracker,
    pub(super) shutdown: CancellationToken,
    pub(super) prompts: Arc<Mutex<TargetPrompts>>,
}

impl RemoteSessionRuntime {
    pub fn new(
        registration: Arc<OnceLock<ProviderSessionRegistration>>,
        harness: Arc<dyn RemoteHarnessPort>,
        tasks: TaskTracker,
        shutdown: CancellationToken,
    ) -> Self {
        Self {
            reply_log: None,
            registration,
            harness,
            tasks,
            shutdown,
            prompts: Arc::default(),
        }
    }

    #[must_use]
    pub fn with_reply_log(mut self, log: Arc<dyn RemoteReplyLogPort>) -> Self {
        self.reply_log = Some(log);
        self
    }
    fn checked_link(
        &self,
        target: &CreateSessionTarget,
    ) -> Result<(&ProviderSessionRegistration, RegisteredWorkLink), LinkCallRefusal> {
        let registrar = self
            .registration
            .get()
            .ok_or(LinkCallRefusal::NotPermitted)?;
        let link = registrar
            .registered_link()
            .map_err(|_| LinkCallRefusal::NotPermitted)?;
        let enrollment = link.enrollment();
        if target.machine_id != enrollment.machine_id
            || target.enrollment_id != enrollment.enrollment_id
            || target.organization_id != enrollment.organization_id
        {
            return Err(LinkCallRefusal::WrongTarget);
        }
        Ok((registrar, link))
    }
}

impl RemoteSessionOpsPort for RemoteSessionRuntime {
    fn execute(
        &self,
        call: MacCall,
        permit: Option<switchboard_message_system::CatchUpPermit>,
    ) -> RuntimeFuture<'_, Result<MacCallReply, LinkCallRefusal>> {
        Box::pin(async move {
            Ok(match call {
                MacCall::ControlSession(Envelope { target, body }) => {
                    let (registration, link) = self.checked_link(&target)?;
                    let permit = permit
                        .filter(|p| p.link() == &link)
                        .ok_or(LinkCallRefusal::WrongTarget)?;
                    let result = registration
                        .apply_remote_control(
                            &permit,
                            body.scope,
                            &|session| self.harness.retire(session),
                            &|session| self.harness.close_reversible(session),
                            &|session| self.harness.reopen(session),
                        )
                        .await;
                    let body = if result.is_ok() {
                        ControlSessionReply::Synced {}
                    } else {
                        ControlSessionReply::Failed {}
                    };
                    MacCallReply::ControlSession(Envelope { target, body })
                }
                MacCall::StagePromptPart(Envelope { target, body }) => {
                    let (registration, link) = self.checked_link(&target)?;
                    let mut state = self.prompts.lock().await;
                    state.check_link(&link);
                    let body = match state.stage(body, registration.clock.monotonic_now()) {
                        Ok(()) => StagePromptPartReply::Staged {},
                        Err(reason) => StagePromptPartReply::Refused { reason },
                    };
                    MacCallReply::StagePromptPart(Envelope { target, body })
                }
                MacCall::PromptSession(Envelope { target, body }) => {
                    let (registrar, link) = self.checked_link(&target)?;
                    let body = self
                        .admit_prompt(registrar, &link, body)
                        .await
                        .unwrap_or_else(|reason| ExecutePromptSessionReply::Refused { reason });
                    MacCallReply::PromptSession(Envelope { target, body })
                }
                MacCall::ReadPromptPart(Envelope { target, body }) => {
                    let (registrar, link) = self.checked_link(&target)?;
                    let mut state = self.prompts.lock().await;
                    state.check_link(&link);
                    let reply = if state.contains(&body.operation_id) {
                        state.read(&body)
                    } else {
                        drop(state);
                        let reply = self.saved_part(registrar, &body).await;
                        if self.checked_link(&target)?.1 != link {
                            return Err(LinkCallRefusal::NotPermitted);
                        }
                        return Ok(MacCallReply::ReadPromptPart(Envelope {
                            target,
                            body: reply,
                        }));
                    };
                    if matches!(
                        reply,
                        ReadPromptPartReply::Part {
                            next_offset: None,
                            ..
                        }
                    ) {
                        state.delivered(&body.operation_id);
                    }
                    MacCallReply::ReadPromptPart(Envelope {
                        target,
                        body: reply,
                    })
                }
                MacCall::DeliverRemotePromptOutcome(Envelope { target, body }) => {
                    let (registration, _) = self.checked_link(&target)?;
                    let body = registration.prompt_waiters.lock().await.deliver(body);
                    MacCallReply::DeliverRemotePromptOutcome(Envelope { target, body })
                }
                _ => return Err(LinkCallRefusal::UnknownCall),
            })
        })
    }
}
