//! Queues a prompt on a managed session the way the ACP route does.
#![expect(
    clippy::expect_used,
    reason = "A fixture prompt must fail its test when it cannot be planned."
)]
use super::cache_warm_fixture::CacheWarmFixture;
use super::cache_warm_history::actor;
use crate::{
    LiveSessionOwnership, LiveSessionOwnershipCheck,
    external_provider_supervisor::{PromptBusyPolicy, ProviderPromptContentsRequest},
    provider_acp_session_loading::session_queue_plan,
    session_owner_calls::InputAcceptance,
};
use collaboration_contracts::{DeliveryFuture, LoadPolicy};
use collaboration_protocol::{
    ConversationOperationFailure, MessageDelivery, OperationId, SessionRef,
};
use session_event_model::{InputId, PromptContent, ProviderSubmission, ProviderTurnInput};

struct NoOtherClient;
impl LiveSessionOwnershipCheck for NoOtherClient {
    fn check<'a>(&'a self, _: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}

impl CacheWarmFixture {
    /// Plans the session's run, loading it if needed, and queues `text` on that run.
    #[expect(
        clippy::result_large_err,
        reason = "Returns the delivery's typed refusal to the test."
    )]
    pub async fn queue_prompt(
        &self,
        operation_id: OperationId,
        target: &SessionRef,
        text: &str,
    ) -> Result<InputAcceptance, ConversationOperationFailure> {
        let plan = session_queue_plan(
            &self.supervisor,
            &self.store,
            &NoOtherClient,
            target,
            LoadPolicy::MayLoad,
        )
        .await
        .expect("plan the queued prompt's run");
        self.supervisor
            .submit_queued_on_run(
                ProviderPromptContentsRequest {
                    operation_id,
                    input_id: InputId::generate(),
                    target: target.clone(),
                    requested_by: actor(),
                    approver: actor(),
                    input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
                        PromptContent::text(text.to_owned()).expect("prompt text"),
                    ])),
                    busy: PromptBusyPolicy::Send(MessageDelivery::Queue),
                },
                plan,
            )
            .await
    }
}
