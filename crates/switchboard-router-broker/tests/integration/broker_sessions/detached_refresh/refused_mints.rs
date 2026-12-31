//! What a gateway is told, what stays saved and what is logged when Sign-in refuses the
//! refresh or the mint. Only a login that a new `central login` must replace is reported as
//! `LoginRequired`.

use std::sync::atomic::Ordering;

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
    let cases: [(&str, ScriptedRefusal, _, &str); 9] = [
        (
            "a crash",
            StatusCode::INTERNAL_SERVER_ERROR.into(),
            UNAVAILABLE,
            "http_5xx http_status=500",
        ),
        (
            "a bad gateway",
            StatusCode::BAD_GATEWAY.into(),
            UNAVAILABLE,
            "http_5xx http_status=502",
        ),
        (
            "an outage",
            StatusCode::SERVICE_UNAVAILABLE.into(),
            UNAVAILABLE,
            "http_5xx http_status=503",
        ),
        (
            "a slow upstream",
            StatusCode::GATEWAY_TIMEOUT.into(),
            UNAVAILABLE,
            "http_5xx http_status=504",
        ),
        (
            "a dropped connection",
            ScriptedRefusal::hang_up(),
            UNAVAILABLE,
            "transport",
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
        (
            "a list that holds the code of an ended grant",
            ScriptedRefusal::with_body(StatusCode::BAD_REQUEST, r#"["invalid_grant"]"#),
            UNAVAILABLE,
            "unexpected_status http_status=400",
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
        expected_log.push(format!(
            "broker_mint broker_reason={reason} failure_kind={logged}"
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
async fn a_refreshed_login_that_cannot_be_saved_is_fetched_again_by_the_next_mint() {
    let log = CapturedLog::install_for_process();
    let gateway = GatewayBroker::start().await;
    let saved = gateway.login.document();
    let mut secrets = login_secrets(&saved);
    let refuse_saves = |refuse| {
        gateway
            .login
            .refuse_successor
            .store(refuse, Ordering::SeqCst);
    };

    refuse_saves(true);
    assert_refused(gateway.ask().await, UNAVAILABLE, "the unsaved login").await;
    assert_eq!(gateway.login.document(), saved);
    refuse_saves(false);
    assert_minted(gateway.ask().await).await;

    assert!(gateway.signin.rotation_saved());
    {
        let evidence = gateway.signin.evidence.lock().unwrap();
        assert_eq!((evidence.refreshes, evidence.replays), (1, 1));
    }
    assert_eq!(
        broker_log(&log),
        ["broker_mint broker_reason=provider_unavailable failure_kind=keychain_save_failed"]
    );
    secrets.extend(login_secrets(&gateway.login.document()));
    assert_no_secret_logged(&log, &secrets);
    gateway.stop().await;
}

/// The owner runs `codex-router central login` while Sign-in refuses the old login's refresh.
#[tokio::test]
async fn a_login_saved_while_the_old_one_is_refused_serves_the_gateway() {
    let log = CapturedLog::install_for_process();
    let mut secrets = Vec::new();
    // With 60 s left on its access token, the new login needs a refresh of its own first.
    for (access_seconds, serves_this_mint) in [(300, true), (60, false)] {
        let gateway = GatewayBroker::start().await;
        secrets.extend(login_secrets(&gateway.login.document()));
        gateway
            .signin
            .refuse_next_refresh(bad_request("invalid_grant"));
        let (socket, gate) = gateway.ask_and_hold_the_refresh().await;
        let old = gateway.login.load().unwrap().unwrap();
        let newer = gateway.signin.log_in_again(access_seconds);
        gateway.login.compare_and_save(Some(&old), &newer).unwrap();
        gate.release.notify_one();

        if serves_this_mint {
            assert_minted(socket).await;
        } else {
            assert_refused(socket, UNAVAILABLE, "a login that needs a refresh").await;
        }
        assert!(gateway.login.load().unwrap().unwrap().as_slice() == newer.as_slice());
        assert_eq!(gateway.signin.evidence.lock().unwrap().refresh_attempts, 1);
        assert_minted(gateway.ask().await).await;
        secrets.extend(login_secrets(&gateway.login.document()));
        gateway.stop().await;
    }
    assert_eq!(
        broker_log(&log),
        ["broker_mint broker_reason=provider_unavailable failure_kind=keychain_changed"]
    );
    assert_no_secret_logged(&log, &secrets);
}

/// Signing in creates a login. It does not repair a person client that could not be set up.
#[tokio::test]
async fn only_a_missing_login_asks_for_one_and_a_missing_person_client_does_not() {
    let log = CapturedLog::install_for_process();
    let without_client = GatewayBroker::start_without_a_provider().await;
    let without_login = GatewayBroker::start().await;
    let mut secrets = login_secrets(&without_client.login.document());
    secrets.extend(login_secrets(&without_login.login.document()));
    without_login.login.delete();

    assert_refused(without_client.ask().await, UNAVAILABLE, "no person client").await;
    assert_refused(without_login.ask().await, LOGIN_REQUIRED, "no login").await;

    assert_eq!(
        broker_log(&log),
        [
            "broker_mint broker_reason=provider_unavailable failure_kind=provider_setup_failed",
            "broker_mint broker_reason=login_required failure_kind=missing_credential",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
    without_client.stop().await;
    without_login.stop().await;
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
            "a list that holds the code of an ended session",
            ScriptedRefusal::with_body(StatusCode::UNAUTHORIZED, r#"["session-required"]"#),
            UNAVAILABLE,
            "provider_unavailable failure_kind=mint_401_other http_status=401",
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
