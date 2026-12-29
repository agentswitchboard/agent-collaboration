//! `HarnessConnection` implementation for `ExternalProviderRuntime`.

use std::sync::Arc;
use switchboard_session_payloads::side_question::SideQuestionReply;

use acp_client_runtime::{ExternalProviderRuntimeError, ProviderCapabilityReport};
use collaboration_protocol::OperationId;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use tokio_util::task::TaskTracker;

use crate::{
    external_provider_supervisor::{
        ConnectionShutdown, HarnessConnection, PromptRefusal, PromptSelectionRefusal,
    },
    session_owner_lifecycle_reports::SessionHarnessProvider,
};

use super::ExternalProviderRuntime;

use switchboard_harness_controller::external_provider_supervisor::harness_connection::{
    ForkCustodyHook, ForkOpening, ForkReply,
};
impl HarnessConnection for ExternalProviderRuntime {
    fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: std::time::Duration,
        cancel: tokio_util::sync::CancellationToken,
        on_forked: ForkCustodyHook,
        on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply> {
        Box::pin(self.client.run_ephemeral_side_question(
            opening,
            question,
            timeout,
            cancel,
            Some(acp_client_runtime::EphemeralForkCustody {
                on_forked,
                on_deleted,
            }),
        ))
    }
    fn delete_ephemeral_fork(&self, id: String) -> RequestFuture<'_, bool> {
        Box::pin(self.client.delete_session_transcript(id))
    }
    fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        Box::pin(self.client.fork_session(opening))
    }
    fn discard_fork(&self, id: String) -> RequestFuture<'_, ()> {
        Box::pin(self.client.discard_fork(id))
    }
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        Arc::new(
            acp_client_runtime::owner_acp_binding::OwnerAcpProvider::new(
                self.client.owner_wire(),
                self.client.owner_approval_bindings(),
                self.client.runtime_clock(),
                tasks,
                self.retirement(),
            ),
        )
    }

    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async move { self.merge_capabilities(observed).await.to_session_model() })
    }

    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async move {
            let capabilities = self.merge_capabilities(observed).await;
            self.client
                .prepare_owner_prompt(input, &capabilities)
                .map_err(prompt_refusal)
        })
    }

    fn take_permission_refusal(
        &self,
        operation: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        self.client.take_permission_refusal(operation)
    }

    fn reuses_setting_confirmation(&self, kind: ProviderSettingKind) -> bool {
        self.client.can_reuse_setting_confirmation(kind)
    }

    fn ended_on_oversized_message(&self) -> bool {
        self.client.frame_limit_exceeded()
    }

    fn notify_session_closed_for_run(
        &self,
        provider_session_id: &str,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        generation: provider_session_machines::SessionGeneration,
    ) {
        self.client
            .owner_approval_bindings()
            .notify_session_closed_for_run(provider_session_id, incarnation, generation);
    }

    fn notify_session_closed(&self, provider_session_id: &str) {
        self.client
            .owner_approval_bindings()
            .notify_session_closed(provider_session_id);
    }

    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        Box::pin(async move {
            self.client.shutdown().await;
            if self.client.shutdown_failed() {
                ConnectionShutdown::OwnerFailedToJoin
            } else {
                ConnectionShutdown::Stopped
            }
        })
    }
}

pub(crate) fn prompt_refusal(error: ExternalProviderRuntimeError) -> PromptRefusal {
    match error {
        ExternalProviderRuntimeError::Behavior(error) => {
            let kind = match error {
                acp_client_runtime::ProviderError::InvalidSelection => {
                    PromptSelectionRefusal::InvalidSelection
                }
                acp_client_runtime::ProviderError::MalformedMetadata => {
                    PromptSelectionRefusal::MalformedMetadata
                }
                acp_client_runtime::ProviderError::Unsupported => {
                    PromptSelectionRefusal::Unsupported
                }
                acp_client_runtime::ProviderError::SourceUnavailable => {
                    PromptSelectionRefusal::SourceUnavailable
                }
            };
            PromptRefusal::Selection {
                kind,
                message: error.to_string(),
            }
        }
        ExternalProviderRuntimeError::UnsupportedContent { content_type } => {
            PromptRefusal::UnsupportedContent { content_type }
        }
        _ => PromptRefusal::Unclassified,
    }
}

impl ExternalProviderRuntime {
    async fn merge_capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> ProviderCapabilityReport {
        let connection = self.client.connection_capability_report().await;
        match observed {
            Some(observed) => connection.with_session_model(&observed),
            None => connection,
        }
    }
}

impl crate::external_provider_supervisor::harness_connection::HostConnection
    for ExternalProviderRuntime
{
    fn attach_approval_custody(
        &self,
        attachment: crate::external_provider_supervisor::harness_connection::HostApprovalAttachment,
    ) {
        self.client.attach_approval_custody(attachment.acp);
    }
}
