//! Expose an in-process provider through the same controller port as a launched agent.
use super::harness_connection::ForkCustodyHook;
use super::{ConnectionShutdown, HarnessConnection, PromptRefusal};
use crate::session_owner_lifecycle_reports::SessionHarnessProvider;
use collaboration_protocol::OperationId;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use switchboard_harness_contracts::{ForkOpening, ForkReply};
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason, SideQuestionRefusalReason, SideQuestionReply,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

type BuildProvider<A> =
    dyn Fn(TaskTracker, Arc<OnceLock<A>>) -> Arc<SessionHarnessProvider> + Send + Sync;

/// Out-of-turn operations on a provider's own connections.
pub trait LocalProtocolControls: Send + Sync {
    fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply>;
    fn discard_fork(&self, child: String) -> RequestFuture<'_, bool>;
    fn delete_ephemeral_fork(&self, child: String) -> RequestFuture<'_, bool>;
    fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: Duration,
        cancel: CancellationToken,
        on_forked: ForkCustodyHook,
        on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply>;
}

/// The Host supplies the provider's methods without coupling its crate to the controller.
pub struct ControlMethods<T> {
    pub provider: T,
    pub fork: fn(&T, ForkOpening) -> RequestFuture<'_, ForkReply>,
    pub discard: fn(&T, String) -> RequestFuture<'_, bool>,
    pub delete: fn(&T, String) -> RequestFuture<'_, bool>,
    pub ask: SideQuestionMethod<T>,
}
type SideQuestionMethod<T> = fn(
    &T,
    ForkOpening,
    String,
    Duration,
    CancellationToken,
    ForkCustodyHook,
    ForkCustodyHook,
) -> RequestFuture<'_, SideQuestionReply>;

impl<T: Send + Sync> LocalProtocolControls for ControlMethods<T> {
    fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        (self.fork)(&self.provider, opening)
    }
    fn discard_fork(&self, child: String) -> RequestFuture<'_, bool> {
        (self.discard)(&self.provider, child)
    }
    fn delete_ephemeral_fork(&self, child: String) -> RequestFuture<'_, bool> {
        (self.delete)(&self.provider, child)
    }
    fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: Duration,
        cancel: CancellationToken,
        on_forked: ForkCustodyHook,
        on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply> {
        (self.ask)(
            &self.provider,
            opening,
            question,
            timeout,
            cancel,
            on_forked,
            on_deleted,
        )
    }
}

pub struct LocalProtocolConnection<A> {
    controls: Option<Arc<dyn LocalProtocolControls>>,
    questions: TaskTracker,
    approvals: Arc<OnceLock<A>>,
    build: Box<BuildProvider<A>>,
    capabilities: fn() -> CapabilityReport,
    prepare: fn(ProviderTurnInput) -> Result<PreparedPrompt, PromptRefusal>,
    retirement: CancellationToken,
}

impl<A> LocalProtocolConnection<A> {
    pub fn new(
        build: impl Fn(TaskTracker, Arc<OnceLock<A>>) -> Arc<SessionHarnessProvider>
        + Send
        + Sync
        + 'static,
        capabilities: fn() -> CapabilityReport,
        prepare: fn(ProviderTurnInput) -> Result<PreparedPrompt, PromptRefusal>,
        retirement: CancellationToken,
    ) -> Self {
        Self {
            controls: None,
            questions: TaskTracker::new(),
            approvals: Arc::default(),
            build: Box::new(build),
            capabilities,
            prepare,
            retirement,
        }
    }

    #[must_use]
    pub fn with_controls(mut self, controls: Arc<dyn LocalProtocolControls>) -> Self {
        self.controls = Some(controls);
        self
    }

    pub fn attach(&self, attachment: A) {
        self.approvals.get_or_init(|| attachment);
    }
}

impl<A: Send + Sync> HarnessConnection for LocalProtocolConnection<A> {
    fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        match &self.controls {
            Some(port) => port.fork_session(opening),
            None => Box::pin(std::future::ready(ForkReply::Unsupported)),
        }
    }

    fn discard_fork(&self, child: String) -> RequestFuture<'_, ()> {
        Box::pin(async move {
            if let Some(port) = &self.controls {
                let _ = port.discard_fork(child).await;
            }
        })
    }

    fn delete_ephemeral_fork(&self, child: String) -> RequestFuture<'_, bool> {
        match &self.controls {
            Some(port) => port.delete_ephemeral_fork(child),
            None => Box::pin(std::future::ready(false)),
        }
    }

    fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: Duration,
        cancel: CancellationToken,
        on_forked: ForkCustodyHook,
        on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply> {
        let Some(port) = self.controls.clone() else {
            return Box::pin(std::future::ready(SideQuestionReply::Refused {
                reason: SideQuestionRefusalReason::NotOfferedByAgent,
            }));
        };
        // The supervisor drops its wait on cancellation. Keep the provider's
        // cleanup and custody hooks alive until they settle.
        let retirement = self.retirement.clone();
        let worker = self.questions.spawn(async move {
            let child = cancel.child_token();
            let run = port.run_ephemeral_side_question(
                opening,
                question,
                timeout,
                child.clone(),
                on_forked,
                on_deleted,
            );
            tokio::pin!(run);
            tokio::select! {
                biased;
                () = retirement.cancelled() => {
                    child.cancel();
                    run.await
                }
                reply = &mut run => reply,
            }
        });
        Box::pin(async move {
            worker.await.unwrap_or(SideQuestionReply::Failed {
                reason: SideQuestionFailureReason::EndedUnknown,
            })
        })
    }

    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        (self.build)(tasks, self.approvals.clone())
    }

    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async move { observed.unwrap_or_else(self.capabilities) })
    }

    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async move { (self.prepare)(input) })
    }

    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }
    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        self.retirement.cancel();
        self.questions.close();
        Box::pin(async move {
            self.questions.wait().await;
            ConnectionShutdown::Stopped
        })
    }
}

#[cfg(test)]
#[path = "local_protocol_connection_test.rs"]
mod tests;
