//! The moments around a load at which two could have a prompt, or two could load its session.
use super::*;
use crate::provider_acp_session_loading::{
    ProviderSessionLoadOutcome, ensure_provider_session_loaded,
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::{
    ConversationCancelRequest, ConversationOperationQueueState, ConversationOperationSettlement,
    ConversationOperationShowRequest, ConversationOperationWaitOutput, ProviderOperationStage,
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
    install_loader(&host, ownership);
    host
}

fn install_loader(host: &Arc<ExternalProviderSupervisor>, ownership: Arc<NotLiveElsewhere>) {
    crate::prompt_session_loader::SavedSessionPromptLoader::install(
        host,
        host.services.fixture_store.clone(),
        ownership,
    );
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

/// The prompt has the load, and its owner does not know of it yet. An explicit load used to take
/// that load over there, and the prompt was told "already being loaded". Now it waits for the
/// prompt's load and has its result.
#[tokio::test]
async fn an_explicit_load_joins_the_load_of_a_prompt() {
    an_explicit_restore_joins_the_load_of_a_prompt(false).await;
}

#[tokio::test]
async fn an_explicit_resume_joins_the_load_of_a_prompt() {
    an_explicit_restore_joins_the_load_of_a_prompt(true).await;
}

async fn an_explicit_restore_joins_the_load_of_a_prompt(resumes: bool) {
    let rig = RestoreRig::new();
    let ownership = Arc::new(NotLiveElsewhere {
        held: Some(tokio::sync::Semaphore::new(0)),
        ..NotLiveElsewhere::default()
    });
    let host = host_with_loader(&rig, Arc::clone(&ownership)).await;
    let (prompt, explicit) = (OperationId::generate(), OperationId::generate());
    host.prompt(rig.prompt_request(prompt.clone(), "before the load"))
        .await
        .expect("the prompt is on record");
    ownership.entered.notified().await;

    let admitted = if resumes {
        host.resume(rig.resume_request(explicit.clone())).await
    } else {
        host.load(rig.load_request(explicit.clone())).await
    };
    admitted.expect("it is on record at once");
    let shown = host
        .show(ConversationOperationShowRequest {
            operation_id: explicit.clone(),
        })
        .await
        .expect("it is on record");
    ownership
        .held
        .as_ref()
        .expect("held")
        .add_permits(tokio::sync::Semaphore::MAX_PERMITS);
    let joined = host
        .wait(wait_request(explicit))
        .await
        .expect("the session is loaded");
    rig.until_wire_request("prompts").await;

    assert_eq!(shown.stage, ProviderOperationStage::Admitted);
    let ConversationOperationWaitOutput::Available { settlement } = joined.output else {
        panic!("it has a result: {joined:?}");
    };
    assert!(
        if resumes {
            matches!(&settlement, ConversationOperationSettlement::Resumed { target, .. } if target == &rig.target)
        } else {
            matches!(&settlement, ConversationOperationSettlement::Loaded { target, .. } if target == &rig.target)
        },
        "{settlement:?}"
    );
    host.shutdown().await.expect("fixture shutdown");
    let restores = rig.wire_receipt()["restores"].as_array().map(Vec::len);
    assert_eq!(restores, Some(1), "one load");
}

/// Two calls with one operation ID, both before their admission, and a cancel of it. One of the
/// two is admitted, and the cancel reaches that one; it used to end the other and say that it
/// worked.
#[tokio::test]
async fn a_cancel_beside_two_calls_with_one_id_reaches_the_admitted_one() {
    let rig = RestoreRig::new();
    let ownership = Arc::new(NotLiveElsewhere {
        held: Some(tokio::sync::Semaphore::new(0)),
        ..NotLiveElsewhere::default()
    });
    let host = host_with_loader(&rig, Arc::clone(&ownership)).await;
    let (prompt, cancel) = (OperationId::generate(), OperationId::generate());
    let (pause, entered, go_on) = admission_pause();
    *host
        .controller
        .test_state()
        .admission_test_pause
        .lock()
        .unwrap() = Some(pause);
    let mut calls = Vec::new();
    let submit = || {
        let (host, request) = (
            Arc::clone(&host),
            rig.prompt_request(prompt.clone(), "never sent"),
        );
        tokio::spawn(async move { host.prompt(request).await })
    };
    calls.push(submit());
    entered.await.expect("the first call is being admitted");
    calls.push(submit());
    let cancelling = tokio::spawn({
        let host = Arc::clone(&host);
        let request = ConversationCancelRequest {
            operation_id: cancel.clone(),
            target_operation_id: prompt.clone(),
            target: rig.target.clone(),
            generation: Some(generation()),
            requested_by: rig.target.clone().into(),
            approver: rig.target.clone().into(),
        };
        async move { host.cancel(request).await }
    });
    tokio::task::yield_now().await;
    assert!(!cancelling.is_finished(), "there is nothing to cancel yet");

    go_on.send(()).expect("the admission goes on");
    for call in calls {
        call.await.expect("call").expect("the prompt is on record");
    }
    cancelling
        .await
        .expect("call")
        .expect("the cancel is admitted");
    host.wait(wait_request(cancel))
        .await
        .expect("the cancel worked");
    let ended = host
        .wait(wait_request(prompt))
        .await
        .expect_err("the prompt is not sent");

    assert_eq!(String::from(ended.message), "cancelled before sending");
    host.prompt(rig.prompt_request(OperationId::generate(), "the only one"))
        .await
        .expect("the next prompt is on record");
    ownership
        .held
        .as_ref()
        .expect("held")
        .add_permits(tokio::sync::Semaphore::MAX_PERMITS);
    rig.until_wire_request("prompts").await;
    host.shutdown().await.expect("fixture shutdown");
    let sent = rig.wire_receipt()["prompts"].as_array().map(Vec::len);
    assert_eq!(sent, Some(1), "only the next prompt was sent");
}

/// The load fails while the call that wants to join it is still being admitted. That call used
/// to look for the load only after its admission, and was told "load it again".
#[tokio::test]
async fn a_load_that_fails_before_the_joining_call_is_admitted_still_gives_its_reason() {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let ownership = Arc::new(NotLiveElsewhere {
        held: Some(tokio::sync::Semaphore::new(0)),
        ..NotLiveElsewhere::default()
    });
    let host = Arc::new(
        rig.open_host_with_adapter(
            &["restore-session-not-found"],
            Arc::new(acp_provider_adapters::CursorAcpBehavior),
        )
        .await,
    );
    install_loader(&host, Arc::clone(&ownership));
    let (prompt, explicit) = (OperationId::generate(), OperationId::generate());
    host.prompt(rig.prompt_request(prompt.clone(), "never sent"))
        .await
        .expect("the prompt is on record");
    ownership.entered.notified().await;
    let (pause, entered, go_on) = admission_pause();
    *host
        .controller
        .test_state()
        .admission_test_pause
        .lock()
        .unwrap() = Some(pause);
    let joining = tokio::spawn({
        let (host, request) = (Arc::clone(&host), rig.load_request(explicit.clone()));
        async move { host.load(request).await }
    });
    entered.await.expect("the call is being admitted");

    ownership
        .held
        .as_ref()
        .expect("held")
        .add_permits(tokio::sync::Semaphore::MAX_PERMITS);
    let of_the_load = host
        .wait(wait_request(prompt))
        .await
        .expect_err("the program does not know the session");
    go_on.send(()).expect("the admission goes on");
    joining.await.expect("call").expect("it is on record");
    let of_the_join = host
        .wait(wait_request(explicit))
        .await
        .expect_err("the load that it joined failed");

    assert_eq!(
        of_the_load.kind,
        ConversationOperationFailureKind::ProviderSessionNotFound
    );
    assert_eq!(of_the_join.kind, of_the_load.kind);
    assert_eq!(of_the_join.message, of_the_load.message);
    assert_eq!(of_the_join.effect, ProviderOperationEffect::None);
    host.shutdown().await.expect("fixture shutdown");
    let restores = rig.wire_receipt()["restores"].as_array().map(Vec::len);
    assert_eq!(restores, Some(1), "one load");
}
