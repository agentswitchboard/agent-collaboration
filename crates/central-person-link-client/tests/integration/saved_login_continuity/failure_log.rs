//! What a refresh or mint logs for each way it can end, and that no secret is among it.

use std::{sync::Arc, sync::mpsc, time::Duration};

use axum::http::StatusCode;
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, PersonLinkError,
    test_support::{
        faulty_item::{FaultyItem, KeychainFault},
        fixture_authority::{EXPIRED_INITIAL_ACCESS, FixtureCredential},
        login_secrets::{TOKEN_STARTS, login_secrets},
        scripted_refusal::ScriptedRefusal,
    },
};
use log_capture_test_support::CapturedLog;
use router_clock::RuntimeClock;

use super::{
    GRANT_REFUSED, TestIssuer, accepted_by_signin, grant_refusal, log_in_during_a_grant_refusal,
    passing_failures,
};

const REFRESH_BUDGET: Duration = Duration::from_secs(30);

/// Every mint in these cases passes Sign-in's checks and then gets the fixture's 503.
const ACCEPTED: &str = "mint_upgrade failure_kind=mint_5xx http_status=503";
const SAVED: &str = "save_successor keychain_action=saved_successor";

/// A scripted answer repeats this in its body, as a broken Sign-in might repeat a token.
const ECHOED: &str = "echoed-refresh-token";

fn assert_no_secret_logged(log: &CapturedLog, secrets: &[String]) {
    let mut named: Vec<_> = secrets
        .iter()
        .map(|secret| ("a saved secret", secret.as_str()))
        .collect();
    named.extend(TOKEN_STARTS);
    named.push(("an answer body", ECHOED));
    log.assert_free_of(&named);
}

async fn call(issuer: &TestIssuer, store: Arc<dyn FleetCredentialStore>) -> PersonLinkError {
    let mut client = issuer.client(store);
    client.list_workspaces().await.unwrap_err()
}

#[tokio::test]
async fn each_answer_to_a_refresh_logs_its_kind_status_and_the_kept_login() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    let mut secrets = Vec::new();
    for (answer, failure) in passing_failures() {
        let mut issuer = TestIssuer::new().await;
        let store = FixtureCredential::new();
        let signin = issuer.refresh_routes(store.clone());
        secrets.extend(login_secrets(&store.document()));
        signin.refuse_next_refresh(answer);
        assert_eq!(call(&issuer, store.clone()).await, failure);
        let kind = failure.failure_kind();
        expected.push(match failure.http_status() {
            Some(status) => format!(
                "token_exchange failure_kind={kind} http_status={status} keychain_action=preserved"
            ),
            None => format!("token_exchange failure_kind={kind} keychain_action=preserved"),
        });
        assert_eq!(call(&issuer, store.clone()).await, accepted_by_signin());
        expected.extend([SAVED.to_owned(), ACCEPTED.to_owned()]);
        secrets.extend(login_secrets(&store.document()));
    }
    assert_eq!(log.steps(), expected);
    // `failure_kind_test` pins each name; these show that the client's own answers reach them.
    for kind in [
        "invalid_dpop_proof",
        "invalid_client",
        "invalid_request",
        "invalid_target",
        "temporarily_unavailable",
        "other_oauth_error",
        "unexpected_status",
        "http_401",
        "http_429",
        "http_5xx",
        "invalid_response",
    ] {
        let named = format!("token_exchange failure_kind={kind} ");
        assert!(
            expected.iter().any(|line| line.starts_with(&named)),
            "{kind}"
        );
    }
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn an_unreachable_a_dropped_and_a_late_sign_in_are_told_apart() {
    let log = CapturedLog::install_for_process();
    let store = FixtureCredential::new();
    let mut dropping = TestIssuer::new().await;
    dropping.hang_up_on_every_request();
    call(&dropping, store.clone()).await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unreachable = format!("https://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut client = dropping.client_at(&unreachable, store.clone());
    client.list_workspaces().await.unwrap_err();
    let mut issuer = TestIssuer::new().await;
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    tokio::join!(call(&issuer, store.clone()), async {
        gate.committed.notified().await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });

    assert_eq!(
        log.steps(),
        [
            "token_exchange failure_kind=transport keychain_action=preserved",
            "token_exchange failure_kind=unreached keychain_action=preserved",
            "token_exchange failure_kind=deadline keychain_action=preserved",
        ]
    );
    assert_no_secret_logged(&log, &login_secrets(&store.document()));
}

#[tokio::test]
async fn a_refused_grant_logs_what_became_of_the_item() {
    let log = CapturedLog::install_for_process();
    let refused_line =
        "token_exchange failure_kind=invalid_grant http_status=400 keychain_action=preserved";
    let mut secrets = Vec::new();
    let answer = || {
        ScriptedRefusal::with_body(
            StatusCode::BAD_REQUEST,
            format!(r#"{{"error":"invalid_grant","error_description":"{ECHOED}"}}"#),
        )
    };

    // Marked.
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    secrets.extend(login_secrets(&store.document()));
    let signin = issuer.refresh_routes(store.clone());
    signin.refuse_next_refresh(answer());
    assert_eq!(call(&issuer, store.clone()).await, GRANT_REFUSED);
    call(&issuer, store).await;

    // The Keychain refuses the mark.
    let store = FaultyItem::around(FixtureCredential::new());
    *store.saves.lock().unwrap() = [KeychainFault::Refuse(FleetCredentialError::Save)].into();
    signin.refuse_next_refresh(answer());
    assert_eq!(call(&issuer, store).await, GRANT_REFUSED);

    // A new login came first, and is read back.
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    log_in_during_a_grant_refusal(&issuer, &signin, &store, 300).await;
    secrets.extend(login_secrets(&store.document()));

    // Something else changed the item, and it cannot be read back.
    let store = FaultyItem::around(FixtureCredential::new());
    *store.saves.lock().unwrap() = [KeychainFault::Refuse(FleetCredentialError::Changed)].into();
    *store.loads.lock().unwrap() = [
        KeychainFault::None,
        KeychainFault::None,
        KeychainFault::Refuse(FleetCredentialError::Read),
    ]
    .into();
    signin.refuse_next_refresh(answer());
    assert_eq!(
        call(&issuer, store).await,
        PersonLinkError::Credential(FleetCredentialError::Changed)
    );

    assert_eq!(
        log.steps(),
        [
            refused_line,
            "mark_login_required failure_kind=invalid_grant http_status=400 keychain_action=marked_login_required",
            "load_credential failure_kind=already_login_required keychain_action=unchanged",
            refused_line,
            "mark_login_required failure_kind=keychain_save_failed keychain_action=failed",
            refused_line,
            "mark_login_required failure_kind=keychain_changed keychain_action=preserved_newer_login",
            ACCEPTED,
            refused_line,
            "mark_login_required failure_kind=keychain_changed keychain_action=preserved_changed",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn a_saved_item_that_cannot_be_used_logs_why() {
    let log = CapturedLog::install_for_process();
    let issuer = TestIssuer::new().await;
    let holding = |item: &str| {
        let store = FixtureCredential::empty();
        store.compare_and_save(None, item.as_bytes()).unwrap();
        store
    };
    call(&issuer, FixtureCredential::empty()).await;
    call(&issuer, holding(r#"{"state":"retired"}"#)).await;
    call(
        &issuer,
        holding(&format!(
            r#"{{"state":"ready","private_key":"bm90LWEta2V5","refresh_token":"saved-refresh","access":{{"token":"{EXPIRED_INITIAL_ACCESS}","expires_at_seconds":1}}}}"#
        )),
    )
    .await;
    // The read without the lock fails, then the read with it.
    let refuse = || KeychainFault::Refuse(FleetCredentialError::Read);
    let store = FaultyItem::around(FixtureCredential::new());
    *store.loads.lock().unwrap() = [refuse(), KeychainFault::None, refuse()].into();
    call(&issuer, store.clone()).await;
    call(&issuer, store).await;
    // A directory stands where the lock file belongs.
    let store = FixtureCredential::new();
    std::fs::create_dir_all(store.refresh_lock_path()).unwrap();
    call(&issuer, store).await;

    assert_eq!(
        log.steps(),
        [
            "load_credential failure_kind=missing_credential keychain_action=unchanged",
            "load_credential failure_kind=invalid_stored_credential keychain_action=unchanged",
            "sign_dpop_proof failure_kind=invalid_private_key keychain_action=preserved",
            "load_credential failure_kind=keychain_read_error keychain_action=unchanged",
            "load_credential failure_kind=keychain_read_error keychain_action=unchanged",
            "acquire_refresh_lock failure_kind=lock_io_error keychain_action=unchanged",
        ]
    );
    log.assert_free_of(&[
        ("the private key", "bm90LWEta2V5"),
        ("the refresh token", "saved-refresh"),
    ]);
}

#[tokio::test]
async fn a_lock_that_is_never_free_logs_a_lock_timeout() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let _signin = issuer.refresh_routes(store.clone());
    std::fs::create_dir_all(store.refresh_lock_path().parent().unwrap()).unwrap();
    let held = std::fs::File::create(store.refresh_lock_path()).unwrap();
    held.lock().unwrap();

    let deadline = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    tokio::join!(call(&issuer, store), async {
        issuer.clock.not_due_check_now(deadline).await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });

    assert_eq!(
        log.steps(),
        ["acquire_refresh_lock failure_kind=lock_timeout keychain_action=unchanged"]
    );
}

/// Hangs one Keychain call past the refresh budget, then ends it. The next command waits for
/// it, so once that command returns the late ending is logged.
async fn hang_one_call(
    issuer: &TestIssuer,
    store: &Arc<FaultyItem>,
    hang: impl FnOnce(mpsc::Receiver<()>),
    let_it_finish: bool,
) {
    let (release, released) = mpsc::channel();
    hang(released);
    let mut client = issuer.client(store.clone());
    let (_, ()) = tokio::join!(client.list_workspaces(), async {
        store.hanging.notified().await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });
    if let_it_finish {
        release.send(()).unwrap();
    }
    drop(release);
    let long = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    assert!(client.drain_refreshes(long).await);
}

#[tokio::test]
async fn a_keychain_call_that_outlives_the_refresh_logs_its_timeout_and_later_its_end() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let signin = issuer.refresh_routes(item.clone());
    let store = FaultyItem::around(item);
    let mut secrets = login_secrets(&store.item.document());
    let hang_load = |released| {
        *store.loads.lock().unwrap() = [KeychainFault::None, KeychainFault::Hang(released)].into();
    };
    let hang_save = |released| {
        *store.saves.lock().unwrap() = [KeychainFault::Hang(released)].into();
    };

    hang_one_call(&issuer, &store, hang_load, true).await;
    hang_one_call(&issuer, &store, hang_load, false).await;
    hang_one_call(&issuer, &store, hang_save, false).await;
    hang_one_call(&issuer, &store, hang_save, true).await;
    secrets.extend(login_secrets(&store.item.document()));
    issuer.clock.advance(Duration::from_secs(300)).unwrap();
    signin.refuse_next_refresh(grant_refusal());
    hang_one_call(&issuer, &store, hang_save, false).await;
    signin.refuse_next_refresh(grant_refusal());
    hang_one_call(&issuer, &store, hang_save, true).await;

    let refused =
        "token_exchange failure_kind=invalid_grant http_status=400 keychain_action=preserved";
    assert_eq!(
        log.steps(),
        [
            "load_credential failure_kind=keychain_load_timeout keychain_action=unchanged",
            "load_credential_late failure_kind=keychain_load_timeout keychain_action=unchanged",
            "load_credential failure_kind=keychain_load_timeout keychain_action=unchanged",
            "load_credential_late failure_kind=keychain_read_error keychain_action=unchanged",
            "save_successor failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "save_successor_late failure_kind=keychain_save_failed keychain_action=preserved",
            "save_successor failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "save_successor_late keychain_action=saved_successor",
            refused,
            "mark_login_required failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "mark_login_required_late failure_kind=keychain_save_failed keychain_action=failed",
            refused,
            "mark_login_required failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "mark_login_required_late failure_kind=invalid_grant keychain_action=marked_login_required",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn a_refresh_that_waits_in_vain_for_an_earlier_keychain_call_logs_it() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let _signin = issuer.refresh_routes(item.clone());
    let store = FaultyItem::around(item);
    let (release, released) = mpsc::channel();
    *store.saves.lock().unwrap() = [KeychainFault::Hang(released)].into();
    let client = issuer.client(store.clone());
    // One client, so its next refresh knows about the call. A gateway credential needs no
    // socket, whose failed opening would end this client.
    let machine = "019f0000-0000-7000-8000-00000000c001".parse().unwrap();
    // The caller waits longer than a refresh, so the refresh is what runs out of time.
    let mint = || {
        let deadline = issuer.clock.monotonic_now().after(REFRESH_BUDGET * 4);
        client.mint_tui_gateway_upgrade(&machine, deadline)
    };
    let (first, ()) = tokio::join!(mint(), async {
        store.hanging.notified().await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });
    assert!(first.is_err());
    let deadline = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    let (second, ()) = tokio::join!(mint(), async {
        issuer.clock.not_due_check_now(deadline).await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });

    assert_eq!(second.err(), Some(PersonLinkError::Deadline));
    assert_eq!(
        log.steps(),
        [
            "save_successor failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "wait_late_keychain_io failure_kind=late_io_timeout keychain_action=unknown_timeout",
        ]
    );
    drop(release);
}

#[tokio::test]
async fn a_successor_that_was_not_saved_logs_whose_item_stays() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let _signin = issuer.refresh_routes(item.clone());
    let store = FaultyItem::around(item);
    *store.saves.lock().unwrap() = [
        KeychainFault::Refuse(FleetCredentialError::Save),
        KeychainFault::Refuse(FleetCredentialError::Changed),
    ]
    .into();
    call(&issuer, store.clone()).await;
    call(&issuer, store.clone()).await;

    assert_eq!(
        log.steps(),
        [
            "save_successor failure_kind=keychain_save_failed keychain_action=preserved",
            "save_successor failure_kind=keychain_changed keychain_action=preserved_changed",
        ]
    );
    assert_no_secret_logged(&log, &login_secrets(&store.item.document()));
}

#[tokio::test]
async fn each_refused_or_unreadable_mint_logs_its_kind_and_no_body() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    call(&issuer, store.clone()).await;
    let mut expected = vec![SAVED.to_owned(), ACCEPTED.to_owned()];
    for (answer, logged) in [
        (
            ScriptedRefusal::from(StatusCode::FORBIDDEN),
            "mint_403 http_status=403",
        ),
        (
            StatusCode::TOO_MANY_REQUESTS.into(),
            "mint_429 http_status=429",
        ),
        (StatusCode::BAD_GATEWAY.into(), "mint_5xx http_status=502"),
        (
            StatusCode::NOT_FOUND.into(),
            "mint_unexpected_status http_status=404",
        ),
        (
            ScriptedRefusal::with_body(StatusCode::OK, format!(r#"{{"token":"{ECHOED}"}}"#)),
            "invalid_mint_response",
        ),
    ] {
        signin.refuse_next_mints(1, answer);
        call(&issuer, store.clone()).await;
        expected.push(format!("mint_upgrade failure_kind={logged}"));
    }
    for (code, logged) in [
        ("session-required", "mint_401_session_required"),
        ("proof-refused", "mint_401_proof_refused"),
        (ECHOED, "mint_401_other"),
    ] {
        signin.refuse_next_mints(2, ScriptedRefusal::naming(StatusCode::UNAUTHORIZED, code));
        call(&issuer, store.clone()).await;
        let refused = format!("mint_upgrade failure_kind={logged} http_status=401");
        expected.extend([refused.clone(), SAVED.to_owned(), refused]);
    }
    let gate = signin.hold_next_access_rejection();
    tokio::join!(call(&issuer, store.clone()), async {
        gate.committed.notified().await;
        issuer.clock.advance(Duration::from_secs(30)).unwrap();
    });
    expected.push("mint_upgrade failure_kind=mint_deadline".to_owned());

    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log, &login_secrets(&store.document()));
}
