//! The moments around a load at which two could have a prompt, or two could load its session.
use super::*;
use crate::provider_acp_session_loading::{
    ProviderSessionLoadOutcome, ensure_provider_session_loaded,
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::{
    ConversationCancelRequest, ConversationOperationQueueState, ConversationOperationShowRequest,
    ProviderOperationStage,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Nobody has the session elsewhere. The check, which is before the owner knows of a load, can
/// be held.
#[derive(Default)]
struct NotLiveElsewhere {
    checks: AtomicUsize,
    held: Option<tokio::sync::Semaphore>,
    entered: tokio::sync::Notify,
}
impl crate::LiveSessionOwnershipCheck for NotLiveElsewhere {
    fn check<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'a, crate::LiveSessionOwnership> {
        Box::pin(async {
            self.checks.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            if let Some(held) = &self.held {
                held.acquire().await.expect("the check goes on").forget();
            }
            Ok(crate::LiveSessionOwnership::NotLive)
        })
    }
}

async fn host_with_loader(
    rig: &RestoreRig,
    ownership: Arc<NotLiveElsewhere>,
) -> Arc<ExternalProviderSupervisor> {
    rig.seed_session().await;
    let host = Arc::new(rig.open_host("restored-in-auto").await);
    crate::prompt_session_loader::SavedSessionPromptLoader::install(
        &host,
        host.services.fixture_store.clone(),
        ownership,
    );
    host
}

/// The load has ended and the owner has not been asked yet. A cancel used to be told "not
/// active" there, and the prompt was sent all the same.
#[tokio::test]
async fn a_cancel_between_the_end_of_the_load_and_the_owner_has_the_prompt() {
    let rig = RestoreRig::new();
    let host = host_with_loader(&rig, Arc::default()).await;
    let (prompt, cancel) = (OperationId::generate(), OperationId::generate());
    let (pause, loaded, go_on) = admission_pause();
    *host
        .controller
        .test_state()
        .before_owner_prompt_test_pause
        .lock()
        .unwrap() = Some((prompt.clone(), pause));
    let admitted = host
        .prompt(rig.prompt_request(prompt.clone(), "never sent"))
        .await
        .expect("the prompt is on record");
    loaded.await.expect("the session is loaded");

    let shown = host
        .show(ConversationOperationShowRequest {
            operation_id: prompt.clone(),
        })
        .await
        .expect("the prompt is on record");
    host.cancel(ConversationCancelRequest {
        operation_id: cancel.clone(),
        target_operation_id: prompt.clone(),
        target: rig.target.clone(),
        generation: Some(generation()),
        requested_by: rig.target.clone().into(),
        approver: rig.target.clone().into(),
    })
    .await
    .expect("the cancel is admitted");
    let cancelled = host.wait(wait_request(cancel)).await;
    go_on.send(()).expect("the prompt goes on");
    let ended = host
        .wait(wait_request(prompt))
        .await
        .expect_err("the prompt is not sent");

    assert_eq!(shown.stage, ProviderOperationStage::Admitted);
    assert_eq!(
        shown.queue_state,
        Some(ConversationOperationQueueState::RouterQueued)
    );
    assert_eq!(shown.input_id, admitted.operation.input_id);
    assert!(shown.input_id.is_some());
    cancelled.expect("the cancel is told that it worked");
    assert_eq!(String::from(ended.message), "cancelled before sending");
    assert_eq!(ended.effect, ProviderOperationEffect::None);
    host.shutdown().await.expect("fixture shutdown");
    assert_eq!(rig.wire_receipt()["prompts"], serde_json::json!([]));
}

/// A message or a wake and a prompt want the session loaded at the same moment, before its owner
/// knows of either. There is one load, and neither is told "already being loaded".
#[tokio::test]
async fn a_message_and_a_prompt_at_the_same_moment_share_one_load() {
    let rig = RestoreRig::new();
    let ownership = Arc::new(NotLiveElsewhere {
        held: Some(tokio::sync::Semaphore::new(0)),
        ..NotLiveElsewhere::default()
    });
    let host = host_with_loader(&rig, Arc::clone(&ownership)).await;
    let store = host.services.fixture_store.clone();
    let message = tokio::spawn({
        let (host, ownership) = (Arc::clone(&host), Arc::clone(&ownership));
        let target = rig.target.clone();
        async move {
            ensure_provider_session_loaded(
                &host,
                &store,
                ownership.as_ref(),
                &target,
                LoadPolicy::MayLoad,
            )
            .await
        }
    });
    ownership.entered.notified().await;
    let prompt = OperationId::generate();
    host.prompt(rig.prompt_request(prompt.clone(), "beside a message"))
        .await
        .expect("the prompt is on record");
    let gate = host.controller.session_load_turn(&rig.target);
    tokio::pin!(gate);
    assert!(
        futures_util::poll!(&mut gate).is_pending(),
        "the message holds the one load"
    );
    assert_eq!(ownership.checks.load(Ordering::SeqCst), 1);

    ownership
        .held
        .as_ref()
        .expect("held")
        .add_permits(tokio::sync::Semaphore::MAX_PERMITS);
    let loaded = message.await.expect("the message's load");
    drop(gate.await);
    rig.until_wire_request("prompts").await;

    assert_eq!(loaded, ProviderSessionLoadOutcome::Ready);
    assert_eq!(
        ownership.checks.load(Ordering::SeqCst),
        1,
        "the prompt found it loaded"
    );
    host.shutdown().await.expect("fixture shutdown");
    let restores = rig.wire_receipt()["restores"].as_array().map(Vec::len);
    assert_eq!(restores, Some(1), "one load");
}
