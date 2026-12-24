use super::*;
use switchboard_harness_contracts::prompt_reply_fixture::PromptErrorCase;
use switchboard_harness_contracts::{AuthorizationTarget, ReplyAdmission, WorkReply};
use switchboard_harness_shared_mechanics::reply_carrier;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn assert_prompt_error(provider_shutdown: CancellationToken, case: PromptErrorCase) {
    let turn = TurnId(Uuid::now_v7());
    let authorization = DispatchAuthorization {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        run: SessionGeneration::from_number(1),
        input_id: InputId::generate(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    };
    let (carrier, mut replies) = reply_carrier(NonZeroUsize::MIN);
    let ReplyAdmission::Reserved(completion) =
        carrier.reserve(authorization.incarnation, std::convert::identity)
    else {
        panic!("reserve prompt completion");
    };
    drop(carrier);
    let correlation = ResponseKind::Prompt {
        quota: None,
        authorization: authorization.clone(),
        turn,
        compact: false,
        reader: None,
        completion,
    };
    // Both waits are ready in the shutdown case. The reply wins the worker's
    // select and enters the owner before any independent retirement event.
    let (reply, connection_lost) = ResponseKind::read_reply(
        std::future::ready(Err(Error::internal_error())),
        &provider_shutdown,
        |_| false,
    )
    .await;
    assert!(
        matches!(reply, Some(Err(_))),
        "consume the ready reply first"
    );
    correlation.complete(
        reply,
        connection_lost,
        &crate::owner_session_setting::tests::ConnectionCatalogueBehavior,
        &crate::owner_wire::concurrent_prompt_turns::ConcurrentPromptTurns::default(),
    );

    assert_eq!(connection_lost, case.connection_lost());
    replies
        .recv()
        .await
        .expect("contract reply")
        .process(|incarnation, actual| {
            assert_eq!(incarnation, authorization.incarnation);
            let correlation = match &actual {
                WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. }) => {
                    assert_eq!(failure.correlation_id.get_version_num(), 7);
                    failure.correlation_id
                }
                _ => Uuid::nil(),
            };
            assert_eq!(actual, case.expected_reply(authorization, correlation));
        });
}

#[tokio::test]
async fn shutdown_reports_connection_loss_even_with_a_ready_error() {
    let shutdown = CancellationToken::new();
    shutdown.cancel();
    assert_prompt_error(shutdown, PromptErrorCase::ProviderRetired).await;
}

#[tokio::test]
async fn live_error_reports_the_coded_prompt_failure() {
    assert_prompt_error(
        CancellationToken::new(),
        PromptErrorCase::ProviderTurnFailed,
    )
    .await;
}
