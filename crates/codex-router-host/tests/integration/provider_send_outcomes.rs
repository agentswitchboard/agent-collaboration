use super::*;
/// How a send to a session ended, in the same words for every door (R12).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SendOutcome {
    Prompted,
    Steered,
    Queued,
    CannotSteer,
}

/// The state the session is in when the second message arrives.
#[derive(Clone, Copy, Debug)]
enum SessionStateAtSend {
    Idle,
    BusySteering,
    BusyNonSteering,
}

/// The door the second message comes through.
#[derive(Clone, Copy, Debug)]
enum Door {
    Mail,
    Cli,
}

fn cursor_steering() -> ExternalProviderLaunchBinding {
    crate::provider_fixture_launch::scripted_acp(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("provider-steering-agent.ts")
                .to_string_lossy()
                .into_owned(),
            "injected".to_owned(),
        ],
    )
    .expect("Cursor binding")
}

/// What one door's message did to a session in `state`, on its own Host:
/// the outcome, plus the evidence each door keeps (mail: its Router ACP
/// receipt naming the operation; a queued message: it runs once after the
/// turn ends), and no session/cancel at the agent.
async fn outcome_through(door: Door, state: SessionStateAtSend) -> SendOutcome {
    let staging = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    let (binding, endpoint) = match state {
        SessionStateAtSend::Idle => (cursor_reactive(&receipt, &[]), "cursor-local"),
        SessionStateAtSend::BusyNonSteering => (
            cursor_reactive(&receipt, &["hold-first-prompt"]),
            "cursor-local",
        ),
        SessionStateAtSend::BusySteering => (cursor_steering(), "cursor-local"),
    };
    let host = ComposedHost::start(binding, endpoint).await;
    let owner = ComposedHost::human("same-outcome-owner");
    let target = host.create(&owner).await;
    if !matches!(state, SessionStateAtSend::Idle) {
        let held = host
            .prompt(
                &target,
                &owner,
                OperationId::generate(),
                "first",
                SHORT_WAIT,
            )
            .await;
        assert!(
            matches!(held, ConversationOperationResult::Pending { .. }),
            "{door:?} {state:?}: the first turn is held: {held:?}"
        );
    }
    if matches!(state, SessionStateAtSend::BusyNonSteering) {
        until_recorded(&receipt, "session/prompt", 1).await;
    }
    let outcome = match door {
        Door::Mail => {
            let receipt = host.mail(&target).await;
            assert_eq!(
                receipt.reachability,
                Some(SessionReachability::ProviderAcp),
                "{door:?} {state:?}: mail keeps its evidence: {receipt:?}"
            );
            assert!(
                matches!(
                    receipt.client,
                    Some(DeliveryClientReceipt::ProviderAcp { .. })
                ),
                "{door:?} {state:?}: mail names its Router operation: {receipt:?}"
            );
            match receipt.outcome {
                DeliveryOutcome::Started => SendOutcome::Prompted,
                DeliveryOutcome::Steered => SendOutcome::Steered,
                DeliveryOutcome::Queued => SendOutcome::Queued,
                other => panic!("{door:?} {state:?}: mail ended {other:?}"),
            }
        }
        Door::Cli => {
            let answer = host
                .prompt_answer(
                    &target,
                    &owner,
                    OperationId::generate(),
                    "second",
                    Duration::from_secs(10),
                    MessageDelivery::Auto,
                )
                .await;
            let result = match answer {
                Ok(result) => result,
                Err(collaboration_client::ConversationClientError::Client(ref error))
                    if error.conversation_failure().is_some_and(|failure| {
                        failure.kind
                            == collaboration_protocol::ConversationOperationFailureKind::CannotSteer
                    }) =>
                {
                    return finish_case(host, &receipt, door, state, SendOutcome::CannotSteer)
                        .await;
                }
                Err(error) => panic!("{door:?} {state:?}: the CLI failed {error:?}"),
            };
            match result {
                ConversationOperationResult::Queued { .. } => SendOutcome::Queued,
                ConversationOperationResult::Completed { ref settlement, .. } => {
                    match settlement.detail {
                        ConversationSettlementDetail::ProviderSteered { .. } => {
                            SendOutcome::Steered
                        }
                        ConversationSettlementDetail::ProviderPrompt { .. } => {
                            SendOutcome::Prompted
                        }
                        _ => panic!("{door:?} {state:?}: the CLI ended {result:?}"),
                    }
                }
                other => panic!("{door:?} {state:?}: the CLI ended {other:?}"),
            }
        }
    };
    finish_case(host, &receipt, door, state, outcome).await
}

/// Lets a held turn end (a queued message then runs once after it), and
/// checks no send interrupted the turn.
async fn finish_case(
    host: ComposedHost,
    receipt: &Path,
    door: Door,
    state: SessionStateAtSend,
    outcome: SendOutcome,
) -> SendOutcome {
    if matches!(state, SessionStateAtSend::BusyNonSteering) {
        node_test_fixture::release_fixture(receipt, ".release").expect("release the held turn");
        if outcome == SendOutcome::Queued {
            until_recorded(receipt, "session/prompt", 2).await;
        }
    }
    let cancels = recorded(receipt, "session/cancel");
    host.runtime.shutdown().await.expect("Host shutdown");
    assert_eq!(cancels, 0, "{door:?} {state:?}: no send interrupts a turn");
    outcome
}

/// Oracle: D1 spec R12 "one send behaviour" and V23, with R12's 16 Nov
/// change: for idle and busy-steerable sessions, an Auto mail delivery and a
/// CLI prompt end prompted or steered the same way. For a busy agent that
/// can't steer, mail still queues and the CLI with no choice says cannot
/// steer. Mail keeps its Router ACP evidence, and neither deadlocks or
/// interrupts the turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_and_cli_outcomes_for_each_session_state() {
    let cases = [
        (
            SessionStateAtSend::Idle,
            (SendOutcome::Prompted, SendOutcome::Prompted),
        ),
        (
            SessionStateAtSend::BusySteering,
            (SendOutcome::Steered, SendOutcome::Steered),
        ),
        (
            SessionStateAtSend::BusyNonSteering,
            (SendOutcome::Queued, SendOutcome::CannotSteer),
        ),
    ];
    for (state, expected) in cases {
        let mail = outcome_through(Door::Mail, state).await;
        let cli = outcome_through(Door::Cli, state).await;
        assert_eq!((mail, cli), expected, "{state:?}");
    }
}

/// T2 refuses an explicit steer while idle or when the running agent cannot steer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_steer_refuses_idle_and_an_unsupported_active_turn() {
    let staging = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("receipt folder");
    let idle_wire = staging.path().join("idle-wire.json");
    let steering = ComposedHost::start(cursor_reactive(&idle_wire, &[]), "cursor-local").await;
    let steering_owner = ComposedHost::human("steer-owner");
    let idle = steering.create(&steering_owner).await;
    let receipt = staging.path().join("wire.json");
    let non_steering = ComposedHost::start(
        cursor_reactive(&receipt, &["hold-first-prompt"]),
        "cursor-local",
    )
    .await;
    let owner = ComposedHost::human("steer-owner");
    let busy = non_steering.create(&owner).await;
    let _held = non_steering
        .prompt(&busy, &owner, OperationId::generate(), "first", SHORT_WAIT)
        .await;
    until_recorded(&receipt, "session/prompt", 1).await;

    // Act
    let idle_input = OperationId::generate();
    let to_idle = steering
        .prompt_answer(
            &idle,
            &steering_owner,
            idle_input.clone(),
            "steer-idle",
            SHORT_WAIT,
            MessageDelivery::Steer,
        )
        .await;
    let idle_prompts = recorded(&idle_wire, "session/prompt");
    let idle_steers = recorded(&idle_wire, "_session/steering");
    let to_non_steering = non_steering
        .prompt_answer(
            &busy,
            &owner,
            OperationId::generate(),
            "steer-busy",
            SHORT_WAIT,
            MessageDelivery::Steer,
        )
        .await;
    let prompts = recorded(&receipt, "session/prompt");
    let cancels = recorded(&receipt, "session/cancel");
    steering.runtime.shutdown().await.expect("Host shutdown");
    non_steering
        .runtime
        .shutdown()
        .await
        .expect("Host shutdown");

    // Assert
    let refusal = |answer: &Result<
        ConversationOperationResult,
        collaboration_client::ConversationClientError,
    >| {
        match answer {
            Err(collaboration_client::ConversationClientError::Client(error)) => error
                .conversation_failure()
                .map(|failure| (failure.kind, String::from(failure.message))),
            _ => None,
        }
    };
    assert_eq!(
        refusal(&to_idle),
        Some((
            collaboration_protocol::ConversationOperationFailureKind::NoActiveTurn,
            "no running turn; send a prompt, or use auto".into(),
        )),
        "{to_idle:?}"
    );
    let Err(collaboration_client::ConversationClientError::Client(error)) = to_idle else {
        panic!("idle steer must return the typed failure");
    };
    let failure = error.conversation_failure().expect("idle refusal");
    assert_eq!(
        failure.effect,
        collaboration_protocol::ProviderOperationEffect::None
    );
    assert_eq!(idle_prompts, 0);
    assert_eq!(idle_steers, 0);
    assert_eq!(
        refusal(&to_non_steering),
        Some((
            collaboration_protocol::ConversationOperationFailureKind::UnsupportedCapability,
            "this harness can't take a steer mid-turn; a turn is running; queue the message or cancel the turn".to_owned()
        )),
        "{to_non_steering:?}"
    );
    assert_eq!(
        prompts, 1,
        "the active-turn refusal did not reach the agent"
    );
    assert_eq!(cancels, 0, "no turn is interrupted");
}

#[tokio::test]
async fn named_steer_reports_no_active_turn_through_the_prompt_api() {
    use crate::provider_acp_steering_route::peer_turn_requests;
    use collaboration_protocol::{ConversationOperationFailureKind, ProviderOperationEffect};
    use tokio::io::AsyncReadExt as _;

    let receipts = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider receipts");
    let wire = receipts.path().join("wire.jsonl");
    let foreground_socket = receipts.path().join("foreground.sock");
    let foreground_listener =
        tokio::net::UnixListener::bind(&foreground_socket).expect("foreground witness socket");
    let launch = crate::provider_fixture_launch::scripted_acp(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("provider-steering-route-agent.ts")
                .display()
                .to_string(),
            "prompt-required".into(),
            foreground_socket.display().to_string(),
            wire.display().to_string(),
        ],
    )
    .expect("Cursor binding");
    let host = ComposedHost::start(launch, "cursor-local").await;
    let actor = ComposedHost::human("steer-owner");
    let target = host.create(&actor).await;

    let idle = host
        .prompt_answer(
            &target,
            &actor,
            OperationId::generate(),
            "idle steer",
            SHORT_WAIT,
            MessageDelivery::Steer,
        )
        .await;
    assert!(peer_turn_requests(&wire).is_empty());
    let ended = {
        let foreground = host.prompt_answer(
            &target,
            &actor,
            OperationId::generate(),
            "held foreground",
            Duration::from_secs(30),
            MessageDelivery::Auto,
        );
        tokio::pin!(foreground);
        let (mut active, _) = tokio::select! {
            event = foreground_listener.accept() => event.expect("peer received the foreground prompt"),
            answer = &mut foreground => panic!("foreground answered before reaching the peer: {answer:?}"),
        };
        let mut notice = [0; 6];
        active
            .read_exact(&mut notice)
            .await
            .expect("foreground take receipt");
        assert_eq!(&notice, b"active");
        let ended = host
            .prompt_answer(
                &target,
                &actor,
                OperationId::generate(),
                "\"follow-up\" · router://fixture",
                SHORT_WAIT,
                MessageDelivery::Steer,
            )
            .await;
        let foreground = foreground.await.expect("foreground completion response");
        assert!(matches!(
            foreground,
            ConversationOperationResult::Completed { .. }
        ));
        ended
    };
    host.runtime.shutdown().await.expect("Host shutdown");

    for answer in [idle, ended] {
        let Err(collaboration_client::ConversationClientError::Client(error)) = answer else {
            panic!("expected the prompt API's typed failure: {answer:?}");
        };
        let failure = error.conversation_failure().expect("prompt refusal");
        assert_eq!(failure.kind, ConversationOperationFailureKind::NoActiveTurn);
        assert_eq!(failure.effect, ProviderOperationEffect::None);
        assert_eq!(
            String::from(failure.message),
            "no running turn; send a prompt, or use auto"
        );
    }
    assert_eq!(
        peer_turn_requests(&wire),
        ["session/prompt", "_session/steering"]
    );
}
