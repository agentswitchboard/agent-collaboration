//! Scripted in-process ACP agent and stub policy/sink for `joined_approval_stack` tests.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "integration test fixtures fail directly on unexpected wire frames"
)]

use std::sync::Arc;

use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, HistoryReplayFuture, PreparedCompact, ProviderBehavior,
    ProviderError, ProviderFacts, ProviderInitializationAuthentication, ProviderUpdate,
    SessionEventSink,
};
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, PromptContent, ProviderSubmission, QuestionRequest, QuestionResponse,
    SessionEvent, SkillView, managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactTurn, RequestCancellation, RequestCancellationSignal,
    RequestFuture, RequestPolicy, StopRequestsCause,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

pub(crate) struct WirePayloads;
impl switchboard_harness_contracts::RequestPolicyPayloads for WirePayloads {
    type Context = u64;
    type OperationId = u64;
    type ApprovalRequest = ApprovalRequest;
    type QuestionRequest = QuestionRequest;
    type QuestionResponse = QuestionResponse;
    type ManagedRefusal = ManagedInteractionRefusal;
}

struct LiveSignal;
impl RequestCancellationSignal for LiveSignal {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

pub(crate) struct RefusalPolicy;
impl RequestPolicy<WirePayloads> for RefusalPolicy {
    fn decide_approval(
        &self,
        _context: ApprovalContext<u64>,
        _request: ApprovalRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        Box::pin(async { Decision::Answer(ApprovalPortOutcome::Cancelled) })
    }
    fn decide_question(
        &self,
        _context: ApprovalContext<u64>,
        _request: QuestionRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
    }
    fn operation_id(&self, context: &u64) -> u64 {
        *context
    }
    fn binding_retirement(&self, _context: &u64) -> Arc<dyn RequestCancellationSignal> {
        Arc::new(LiveSignal)
    }
    fn bind_owner_scope(&self, _context: &mut u64, _turn: ExactTurn) {}
    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        Some(ManagedInteractionRefusal::ApprovalsUnavailableOnBuild)
    }
    fn cancel_after_managed_refusal(
        &self,
        _context: ApprovalContext<u64>,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
    fn stop_all(
        &self,
        _context: u64,
        _turn: ExactTurn,
        _cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

pub(crate) struct NoopSink;
impl SessionEventSink for NoopSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: SkillView,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }
    fn begin_history_replay(&self, _session_id: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _session_id: &str, _event: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}

pub(crate) struct PlainBehavior;
impl ProviderBehavior for PlainBehavior {
    fn question_extension(&self) -> Option<&dyn acp_client_runtime::ProviderQuestionExtension> {
        acp_provider_adapters::CursorAcpBehavior.question_extension()
    }
    fn initialization_authentication(&self) -> ProviderInitializationAuthentication {
        ProviderInitializationAuthentication::NotRequested
    }
    fn can_reuse_setting_confirmation(
        &self,
        _: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        true
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        acp_client_runtime::ModelMetadataSource::Unavailable
    }
    fn decode_model_metadata(
        &self,
        _: &Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        provider_session_machines::ModelReasoningMetadata::Unknown(
            provider_session_machines::ModelReasoningUnknown::UnsupportedSource,
        )
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        acp_client_runtime::AutoPermissionMode::UNREALIZED
    }
    fn observe(&self, _: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        Ok(ProviderFacts::default())
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        Ok(submission.content)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        Err(ProviderError::Unsupported)
    }
}

pub(crate) struct ScriptedAgent {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl ScriptedAgent {
    pub(crate) fn new(stream: DuplexStream) -> Self {
        let (read, writer) = tokio::io::split(stream);
        Self {
            lines: BufReader::new(read).lines(),
            writer,
        }
    }

    pub(crate) async fn send(&mut self, msg: Value) {
        self.writer
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .expect("write");
        self.writer.flush().await.expect("flush");
    }

    pub(crate) async fn read(&mut self) -> Value {
        let line = self
            .lines
            .next_line()
            .await
            .expect("read")
            .expect("stream open");
        serde_json::from_str(&line).expect("json frame")
    }

    pub(crate) async fn sync(&mut self) {
        self.send(json!({"jsonrpc":"2.0","id":"sync-bar","method":"unknown/bar","params":{}}))
            .await;
        let reply = self.read().await;
        assert_eq!(reply["id"], "sync-bar");
    }
}
