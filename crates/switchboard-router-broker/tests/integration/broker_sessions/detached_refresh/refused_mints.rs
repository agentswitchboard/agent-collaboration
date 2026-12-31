//! What a gateway is told, what stays saved and what is logged when Sign-in refuses the
//! refresh or the mint. Only a login that a new `central login` must replace is reported as
//! `LoginRequired`.

use axum::http::StatusCode;
use central_person_link_client::test_support::{
    login_secrets::{TOKEN_STARTS, login_secrets},
    scripted_refusal::ScriptedRefusal,
};
use log_capture_test_support::CapturedLog;

use super::*;

const LOGIN_REQUIRED: (MintRefusalReason, Option<u64>) = (MintRefusalReason::LoginRequired, None);
const UNAVAILABLE: (MintRefusalReason, Option<u64>) =
    (MintRefusalReason::ProviderUnavailable, None);
const RATE_LIMITED: (MintRefusalReason, Option<u64>) =
    (MintRefusalReason::RateLimited, Some(10_000));

async fn assert_refused(
    mut socket: UnixStream,
    expected: (MintRefusalReason, Option<u64>),
    case: &str,
) {
    let MintBearerResponse::Refused {
        reason,
        retry_after_ms,
        ..
    } = read_secret_frame(&mut socket).await.unwrap()
    else {
        panic!("{case}: the mint was not refused");
    };
    assert_eq!((reason, retry_after_ms), expected, "{case}");
}

fn broker_log(log: &CapturedLog) -> Vec<String> {
    log.steps()
        .into_iter()
        .filter(|step| step.starts_with("broker_mint "))
        .collect()
}

fn assert_no_secret_logged(log: &CapturedLog, secrets: &[String]) {
    let mut named: Vec<_> = secrets
        .iter()
        .map(|secret| ("a saved secret", secret.as_str()))
        .collect();
    named.extend(TOKEN_STARTS);
    log.assert_free_of(&named);
}

fn bad_request(code: &str) -> ScriptedRefusal {
    ScriptedRefusal::naming(StatusCode::BAD_REQUEST, code)
}

fn unauthorized(code: &str) -> ScriptedRefusal {
    ScriptedRefusal::naming(StatusCode::UNAUTHORIZED, code)
}

#[tokio::test]
async fn a_refresh_that_fails_for_now_keeps_the_login_and_the_next_mint_succeeds() {
    let log = CapturedLog::install_for_process();
    let mut secrets = Vec::new();
    let mut expected_log = Vec::new();
    let cases: [(&str, ScriptedRefusal, _, &str); 4] = [
        (
            "an outage",
            StatusCode::SERVICE_UNAVAILABLE.into(),
            UNAVAILABLE,
            "http_5xx http_status=503",
        ),
        (
            "a rate limit",
            StatusCode::TOO_MANY_REQUESTS.into(),
            RATE_LIMITED,
            "http_429 http_status=429",
        ),
        (
            "a refused client",
            StatusCode::UNAUTHORIZED.into(),
            UNAVAILABLE,
            "http_401 http_status=401",
        ),
        (
            "a refused proof",
            bad_request("invalid_dpop_proof"),
            UNAVAILABLE,
            "invalid_dpop_proof http_status=400",
        ),
    ];
    for (case, answer, told, logged) in cases {
        let gateway = GatewayBroker::start().await;
        let saved = gateway.login.document();
        secrets.extend(login_secrets(&saved));
        gateway.signin.refuse_next_refresh(answer);

        assert_refused(gateway.ask().await, told, case).await;
        assert_eq!(gateway.login.document(), saved, "{case}");
        let reason = match told.0 {
            MintRefusalReason::RateLimited => "rate_limited",
            _ => "provider_unavailable",
        };
        let (kind, status) = logged.split_once(' ').unwrap();
        expected_log.push(format!(
            "broker_mint broker_reason={reason} failure_kind={kind} {status}"
        ));

        gateway
            .clock
            .advance(Duration::from_millis(told.1.unwrap_or_default()))
            .unwrap();
        assert_minted(gateway.ask().await).await;
        assert!(gateway.signin.rotation_saved(), "{case}");
        secrets.extend(login_secrets(&gateway.login.document()));
        gateway.stop().await;
    }
    assert_eq!(broker_log(&log), expected_log);
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn a_grant_that_sign_in_ended_asks_for_a_login_and_is_not_sent_again() {
    let log = CapturedLog::install_for_process();
    let gateway = GatewayBroker::start().await;
    let secrets = login_secrets(&gateway.login.document());
    gateway
        .signin
        .refuse_next_refresh(bad_request("invalid_grant"));

    assert_refused(gateway.ask().await, LOGIN_REQUIRED, "the refused refresh").await;
    assert_eq!(gateway.login.document()["state"], "loginRequired");
    assert_refused(gateway.ask().await, LOGIN_REQUIRED, "the next mint").await;

    assert_eq!(gateway.signin.evidence.lock().unwrap().refresh_attempts, 1);
    assert_eq!(
        broker_log(&log),
        [
            "broker_mint broker_reason=login_required failure_kind=invalid_grant http_status=400",
            "broker_mint broker_reason=login_required failure_kind=already_login_required",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
    gateway.stop().await;
}

/// The client refreshes once after a `401`, so Sign-in refuses the retry as well here.
#[tokio::test]
async fn a_twice_refused_mint_asks_for_a_login_only_when_the_session_ended() {
    let log = CapturedLog::install_for_process();
    let mut secrets = Vec::new();
    let mut expected_log = Vec::new();
    for (case, answer, told, logged) in [
        (
            "an ended session",
            unauthorized("session-required"),
            LOGIN_REQUIRED,
            "login_required failure_kind=mint_401_session_required http_status=401",
        ),
        (
            "a refused proof",
            unauthorized("proof-refused"),
            UNAVAILABLE,
            "provider_unavailable failure_kind=mint_401_proof_refused http_status=401",
        ),
        (
            "an unexplained refusal",
            StatusCode::UNAUTHORIZED.into(),
            UNAVAILABLE,
            "provider_unavailable failure_kind=mint_401_other http_status=401",
        ),
        (
            "a refused organization",
            ScriptedRefusal::naming(StatusCode::FORBIDDEN, "organization-refused"),
            UNAVAILABLE,
            "provider_unavailable failure_kind=mint_403 http_status=403",
        ),
        (
            "a rate limit",
            StatusCode::TOO_MANY_REQUESTS.into(),
            RATE_LIMITED,
            "rate_limited failure_kind=mint_429 http_status=429",
        ),
    ] {
        let gateway = GatewayBroker::start().await;
        let refusals = if answer.status == StatusCode::UNAUTHORIZED {
            2
        } else {
            1
        };
        gateway.signin.refuse_next_mints(refusals, answer);

        assert_refused(gateway.ask().await, told, case).await;

        assert_eq!(
            gateway.signin.evidence.lock().unwrap().rejected_mints,
            refusals,
            "{case}"
        );
        // The refusal of one mint does not end the saved login.
        assert!(gateway.signin.rotation_saved(), "{case}");
        expected_log.push(format!("broker_mint broker_reason={logged}"));
        secrets.extend(login_secrets(&gateway.login.document()));
        gateway.stop().await;
    }
    assert_eq!(broker_log(&log), expected_log);
    assert_no_secret_logged(&log, &secrets);
}
