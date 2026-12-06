//! A write leaves the client with a fixed operation id, and every uncertain ending of its
//! exchange answers that id: the client's own 45-second deadline (which outlasts the
//! Router's 30-second Central budget), and a connection dropped mid-call. A failure that
//! proves nothing reached the Router stays an error; reads never invent a lost write. Time
//! comes only from the injected manual clock.

use std::{sync::Arc, time::Duration};

use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_coordination_ports::approval_tools::{
    ApprovalDecideArguments, ApprovalListArguments, ApprovalLostAnswer, ApprovalOperationId,
    ApprovalPassOnArguments, ApprovalToolRefusal, ApprovalToolResult, ProviderAnswer,
};

use super::*;

#[expect(
    dead_code,
    clippy::duplicate_mod,
    reason = "the client's one scripted API serves its integration target and these private \
              cases (which need the injected-clock connect), each using a different subset"
)]
#[path = "../tests/support/scripted_api.rs"]
mod scripted_api;
use scripted_api::ScriptedApi;

const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const SUPPLIED_OPERATION: &str = "019f0000-0000-7000-8000-0000000000aa";
const START: &str = "2026-12-05T10:00:00.123Z";
/// `START` in Unix milliseconds.
const START_MILLIS: i64 = 1_796_464_800_123;

fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(START.parse().unwrap()))
}

async fn client(api: &ScriptedApi, clock: Arc<ManualClock>) -> CollaborationClient {
    CollaborationClient::connect_with_clock(api.directory(), "approval-proof", "1", clock)
        .await
        .unwrap()
}

fn decide(operation_id: Option<&str>) -> ApprovalDecideArguments {
    ApprovalDecideArguments {
        caller_session_id: None,
        request_id: REQUEST.parse().unwrap(),
        answer: serde_json::from_value::<ProviderAnswer>(
            json!({"kind": "approval", "optionId": 1}),
        )
        .unwrap(),
        operation_id: operation_id.map(|id| id.parse().unwrap()),
    }
}

fn lost_write<Reply>(operation_id: ApprovalOperationId) -> ApprovalToolResult<Reply> {
    ApprovalToolResult::Refused(ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Write {
        operation_id,
    }))
}

#[test]
fn an_omitted_id_is_a_uuidv7_stamped_from_the_injected_clock() {
    let clock = manual_clock();

    let minted = mint_operation_id(clock.as_ref()).unwrap();

    let uuid = uuid::Uuid::parse_str(&minted.to_string()).unwrap();
    assert_eq!(uuid.get_version_num(), 7);
    let (seconds, nanos) = uuid.get_timestamp().unwrap().to_unix();
    assert_eq!(
        i64::try_from(seconds).unwrap() * 1_000 + i64::from(nanos / 1_000_000),
        START_MILLIS
    );
}

#[tokio::test]
async fn a_held_omitted_id_decide_outlasts_the_routers_budget_and_returns_its_minted_id() {
    // Arrange
    let clock = manual_clock();
    let (api, mut calls) = ScriptedApi::start_with_clock(clock.clone()).unwrap();
    let client = client(&api, clock.clone()).await;
    let client_deadline = clock.monotonic_now().after(Duration::from_secs(45));

    // Act: the Router accepts the call and never answers.
    let decided = tokio::spawn(async move { client.approval_decide(decide(None)).await });
    let held = calls.next().await.unwrap();
    let sent = held.arguments["operationId"].as_str().unwrap().to_owned();
    // The Router's own budget (30 s) ends first: the client is still waiting for its answer.
    clock.advance(Duration::from_secs(30)).unwrap();
    clock.not_due_check_now(client_deadline).await;
    assert!(
        !decided.is_finished(),
        "the client gave up before the Router's budget"
    );
    clock.advance(Duration::from_secs(15)).unwrap();
    let result = decided.await.unwrap().unwrap();
    drop(held);

    // Assert: the id the CLI prints is exactly the id the Router received.
    assert_eq!(
        uuid::Uuid::parse_str(&sent).unwrap().get_version_num(),
        7,
        "{sent}"
    );
    assert_eq!(result, lost_write(sent.parse().unwrap()));
}

#[tokio::test]
async fn a_supplied_id_is_sent_unchanged_and_a_dropped_answer_returns_it() {
    // Arrange
    let clock = manual_clock();
    let (api, mut calls) = ScriptedApi::start_with_clock(clock.clone()).unwrap();
    let client = client(&api, clock).await;
    let arguments = ApprovalPassOnArguments {
        caller_session_id: None,
        request_id: REQUEST.parse().unwrap(),
        operation_id: Some(SUPPLIED_OPERATION.parse().unwrap()),
    };

    // Act
    let observed = async {
        let call = calls.next().await.unwrap();
        let sent = call.arguments["operationId"].clone();
        call.lose_response();
        sent
    };
    let (result, sent) = tokio::join!(client.approval_pass_on(arguments), observed);

    // Assert
    assert_eq!(sent, json!(SUPPLIED_OPERATION));
    assert_eq!(
        result.unwrap(),
        lost_write(SUPPLIED_OPERATION.parse().unwrap())
    );
}

#[tokio::test]
async fn a_router_that_cannot_be_reached_is_an_error_not_a_lost_write() {
    // Arrange: the socket is gone after connecting, so nothing can reach the Router.
    let clock = manual_clock();
    let (api, _calls) = ScriptedApi::start_with_clock(clock.clone()).unwrap();
    let client = client(&api, clock).await;
    std::fs::remove_file(api.directory().join("control.sock")).unwrap();

    // Act
    let result = client
        .approval_decide(decide(Some(SUPPLIED_OPERATION)))
        .await;

    // Assert
    assert!(
        matches!(&result, Err(ClientError::Transport(source))
            if source.kind() == std::io::ErrorKind::NotFound),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_read_with_a_dropped_answer_stays_an_error() {
    // Arrange
    let clock = manual_clock();
    let (api, mut calls) = ScriptedApi::start_with_clock(clock.clone()).unwrap();
    let client = client(&api, clock).await;

    // Act
    let observed = async { calls.next().await.unwrap().lose_response() };
    let (result, ()) = tokio::join!(
        client.approval_list(ApprovalListArguments {
            caller_session_id: None,
            cursor: None,
        }),
        observed
    );

    // Assert
    assert!(result.is_err(), "{result:?}");
}

/// The id a lost write names, if the result is one.
fn lost_id<Reply>(result: &ApprovalToolResult<Reply>) -> Option<ApprovalOperationId> {
    if let ApprovalToolResult::Refused(ApprovalToolRefusal::AnswerLost(
        ApprovalLostAnswer::Write { operation_id },
    )) = result
    {
        Some(operation_id.clone())
    } else {
        None
    }
}

#[tokio::test]
async fn an_unreadable_reply_to_either_write_returns_its_minted_id_and_a_pre_tool_4xx_does_not() {
    // (status line, content type, body, whether the write may have reached a tool)
    let answers = [
        (
            "200 OK",
            "application/json",
            "{\"jsonrpc\":\"2.0\",\"id\":1,",
            true,
        ),
        ("500 Internal Server Error", "text/plain", "failed", true),
        ("408 Request Timeout", "text/plain", "slow", true),
        ("400 Bad Request", "text/plain", "bad request", false),
    ];
    for (status, content_type, body, uncertain) in answers {
        for pass_on in [false, true] {
            // Arrange
            let clock = manual_clock();
            let (api, mut calls) = ScriptedApi::start_with_clock(clock.clone()).unwrap();
            let client = client(&api, clock).await;
            let answered = async {
                let call = calls.next().await.unwrap();
                let sent = call.arguments["operationId"].as_str().unwrap().to_owned();
                call.respond_raw(status, content_type, body);
                sent
            };

            // Act
            let (lost, sent) = if pass_on {
                let arguments = ApprovalPassOnArguments {
                    caller_session_id: None,
                    request_id: REQUEST.parse().unwrap(),
                    operation_id: None,
                };
                let (result, sent) = tokio::join!(client.approval_pass_on(arguments), answered);
                (result.map(|result| lost_id(&result)), sent)
            } else {
                let (result, sent) = tokio::join!(client.approval_decide(decide(None)), answered);
                (result.map(|result| lost_id(&result)), sent)
            };

            // Assert
            assert_eq!(
                uuid::Uuid::parse_str(&sent).unwrap().get_version_num(),
                7,
                "{sent}"
            );
            if uncertain {
                assert_eq!(
                    lost.unwrap(),
                    Some(sent.parse().unwrap()),
                    "{status} to {}",
                    if pass_on { "pass-on" } else { "decide" }
                );
            } else {
                assert!(
                    matches!(&lost, Err(ClientError::Protocol(message))
                        if *message == crate::api_connection::REQUEST_REFUSED),
                    "{status}: {lost:?}"
                );
            }
        }
    }
}

#[test]
fn only_uncertain_endings_become_a_lost_write() {
    let id: ApprovalOperationId = SUPPLIED_OPERATION.parse().unwrap();
    let recovered = |error: ClientError| lost_write_recovers::<()>(Err(error), id.clone());

    for uncertain in [
        ClientError::Timeout,
        ClientError::Transport(std::io::ErrorKind::ConnectionReset.into()),
        ClientError::Transport(std::io::ErrorKind::UnexpectedEof.into()),
        ClientError::Protocol("API stream ended without an answer"),
        ClientError::Protocol(crate::api_connection::REPLY_UNREADABLE),
    ] {
        assert_eq!(recovered(uncertain).unwrap(), lost_write(id.clone()));
    }
    for definite in [
        ClientError::Transport(std::io::ErrorKind::ConnectionRefused.into()),
        ClientError::Transport(std::io::ErrorKind::NotFound.into()),
        ClientError::Protocol(crate::api_connection::BEARER_REFUSED),
        ClientError::Protocol(crate::api_connection::REQUEST_REFUSED),
        ClientError::Rejected {
            code: -32050,
            data: Some(json!({"kind": "authenticationRequired"})),
        },
        ClientError::Overloaded {
            message: "busy".to_owned(),
        },
    ] {
        assert!(recovered(definite).is_err());
    }
}
