//! What a machine refresh logs for each way Sign-in can fail it, and that no token or answer
//! body is among it.

use std::time::Duration;

use axum::http::StatusCode;
use log_capture_test_support::CapturedLog;
use switchboard_machine_enrollment::AccessRequest;

use super::{
    refresh_reply_identity::enrolled_store,
    scripted_sign_in::{
        ENROLLMENT_ID, INITIAL_REFRESH, ROTATED_ACCESS, ROTATED_REFRESH, Reply, SignInScript,
        machine_id, organization_id, token_reply,
    },
};

/// How long a refresh waits for Sign-in's whole answer.
const SIGN_IN_WAIT: Duration = Duration::from_secs(30);

fn line(step: &str, fields: &str) -> String {
    format!("{step} enrollment_id={ENROLLMENT_ID} {fields}")
}

fn exchange(fields: &str) -> Vec<String> {
    vec![line("machine_token_exchange", fields)]
}

fn assert_no_secret_logged(log: &CapturedLog) {
    log.assert_free_of(&[
        ("the saved refresh token", INITIAL_REFRESH),
        ("the rotated access token", ROTATED_ACCESS),
        ("the rotated refresh token", ROTATED_REFRESH),
    ]);
}

/// Repeats tokens in a refusal, as a broken Sign-in might.
fn refusal(status: StatusCode, error: &str) -> Reply {
    let body = serde_json::json!({
        "error": error,
        "reason": format!("{INITIAL_REFRESH} {ROTATED_REFRESH}"),
    });
    Reply::new(status, body.to_string())
}

async fn refused_lease(script: &SignInScript) {
    let (store, _) = enrolled_store(script).await;
    script
        .client
        .refresh_owner(store, machine_id(), organization_id())
        .lease(AccessRequest::Usable)
        .await
        .expect_err("no usable login");
}

#[tokio::test]
async fn each_answer_that_gives_no_login_logs_its_kind_and_status() {
    let log = CapturedLog::install_for_process();
    let another_enrollment = serde_json::json!({
        "access_token": ROTATED_ACCESS, "refresh_token": ROTATED_REFRESH,
        "expires_in": 60, "expires_at": 60,
        "token_type": "Bearer", "scope": "offline_access",
        "machine_client_id": "019a0000-0000-7000-8000-00000000000a"
    })
    .to_string();
    let mut expected = Vec::new();
    for (answer, lines) in [
        (
            Reply::rate_limit("7"),
            exchange("failure_kind=http_429 http_status=429 retry_after_secs=7"),
        ),
        (
            refusal(StatusCode::SERVICE_UNAVAILABLE, "invalid_grant"),
            exchange("failure_kind=http_5xx http_status=503"),
        ),
        (
            refusal(StatusCode::NETWORK_AUTHENTICATION_REQUIRED, "invalid_grant").after("9"),
            exchange("failure_kind=http_5xx http_status=511 retry_after_secs=9"),
        ),
        (
            Reply::cut_off(StatusCode::OK, ROTATED_REFRESH.to_owned()),
            exchange("failure_kind=body_read_error http_status=200"),
        ),
        (
            Reply::chunked(StatusCode::OK, vec![ROTATED_REFRESH.repeat(4_000)]),
            exchange("failure_kind=oversized_reply http_status=200"),
        ),
        (
            refusal(StatusCode::BAD_REQUEST, "invalid_request"),
            exchange("failure_kind=invalid_request http_status=400"),
        ),
        (
            refusal(StatusCode::BAD_REQUEST, ROTATED_REFRESH),
            exchange("failure_kind=unknown_error http_status=400"),
        ),
        (
            Reply::new(StatusCode::OK, ROTATED_REFRESH.to_owned()),
            exchange("failure_kind=malformed_answer http_status=200"),
        ),
        (
            Reply::new(StatusCode::FORBIDDEN, ROTATED_REFRESH.to_owned()),
            exchange("failure_kind=unexpected_status http_status=403"),
        ),
        (
            refusal(StatusCode::BAD_REQUEST, "invalid_grant"),
            vec![
                line(
                    "machine_token_exchange",
                    "failure_kind=grant_refused http_status=400",
                ),
                line("machine_retire_enrollment", "failure_kind=grant_refused"),
            ],
        ),
        (
            refusal(StatusCode::BAD_REQUEST, "invalid_client"),
            vec![
                line(
                    "machine_token_exchange",
                    "failure_kind=invalid_client http_status=400",
                ),
                line("machine_retire_enrollment", "failure_kind=invalid_client"),
            ],
        ),
        (
            Reply::new(StatusCode::OK, another_enrollment),
            vec![
                line(
                    "machine_token_exchange",
                    "failure_kind=wrong_enrollment http_status=200",
                ),
                line("machine_save_rotation", "failure_kind=wrong_enrollment"),
            ],
        ),
    ] {
        refused_lease(&SignInScript::token_responses([answer]).await).await;
        expected.extend(lines);
    }
    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}

#[tokio::test]
async fn an_unreachable_and_a_late_sign_in_are_told_apart() {
    let log = CapturedLog::install_for_process();
    let mut unreachable = SignInScript::token_responses([]).await;
    unreachable.stop_listening().await;
    refused_lease(&unreachable).await;

    let (late, _release) = token_reply(ROTATED_ACCESS, ROTATED_REFRESH).hold();
    let mut script = SignInScript::token_responses([late]).await;
    let (store, _) = enrolled_store(&script).await;
    let owner = script
        .client
        .refresh_owner(store, machine_id(), organization_id());
    let (lease, ()) = tokio::join!(owner.lease(AccessRequest::Usable), async {
        script.observations.recv().await.expect("the refresh");
        script.clock.advance(SIGN_IN_WAIT).expect("the wait ends");
    });
    lease.expect_err("no answer in time");

    assert_eq!(
        log.steps(),
        [
            line(
                "machine_token_exchange",
                "failure_kind=connect_or_transport"
            ),
            line("machine_token_exchange", "failure_kind=timeout"),
        ]
    );
    assert_no_secret_logged(&log);
}
