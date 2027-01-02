//! What a refresh or mint logs for each way it can end, and that no secret is among it.

use std::{
    pin::{Pin, pin},
    sync::{Arc, mpsc},
    time::Duration,
};

use axum::http::StatusCode;
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, PersonLinkError, TokenExchangeError,
    test_support::{
        faulty_item::{FaultyItem, KeychainFault},
        fixture_authority::{
            EXPIRED_INITIAL_ACCESS, FixtureCredential, INITIAL_SECONDS, IssuerKey, fleet_claims,
        },
        login_secrets::{TOKEN_STARTS, login_secrets},
        scripted_refusal::ScriptedRefusal,
    },
};
use collaboration_central_conformance::signin_fixtures::ORGANIZATION;
use log_capture_test_support::CapturedLog;
use router_clock::ClockNow;
use serde_json::json;

use super::{
    super::PERSON, GRANT_REFUSED, TestIssuer, accepted_by_signin, change_during_a_grant_refusal,
    exchange_failed, grant_refusal, passing_failures, replace_item,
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
        "transport",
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

    assert_eq!(
        log.steps(),
        [
            REFUSED_GRANT,
            "mark_login_required failure_kind=invalid_grant http_status=400 keychain_action=marked_login_required",
            "load_credential failure_kind=already_login_required keychain_action=unchanged",
            REFUSED_GRANT,
            "mark_login_required failure_kind=keychain_save_failed keychain_action=failed",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
}

const REFUSED_GRANT: &str =
    "token_exchange failure_kind=invalid_grant http_status=400 keychain_action=preserved";
const KEPT_CHANGED: &str =
    "mark_login_required failure_kind=keychain_changed keychain_action=preserved_changed";
const KEPT_NEWER_LOGIN: &str =
    "mark_login_required failure_kind=keychain_changed keychain_action=preserved_newer_login";
const NO_LOGIN_SAVED: &str =
    "load_credential failure_kind=invalid_stored_credential keychain_action=unchanged";
const ITEM_CHANGED: PersonLinkError = PersonLinkError::Credential(FleetCredentialError::Changed);

/// Another program changes the item before the refused login can be marked. Only a login that
/// is read back whole is called a newer login.
#[tokio::test]
async fn an_item_changed_during_a_refused_grant_logs_what_is_saved_now() {
    enum Now {
        /// A login whose access token lasts this many seconds.
        Login(i64),
        Item(&'static str),
        Deleted,
    }
    let log = CapturedLog::install_for_process();
    let mut secrets = Vec::new();
    let mut expected = Vec::new();
    let read_error = "load_credential failure_kind=keychain_read_error keychain_action=unchanged";
    let cases: [(&str, Now, Option<FleetCredentialError>, _, &[&str]); 7] = [
        (
            "a usable login",
            Now::Login(300),
            None,
            accepted_by_signin(),
            &[KEPT_NEWER_LOGIN, ACCEPTED],
        ),
        (
            "a login that needs its own refresh",
            Now::Login(60),
            None,
            ITEM_CHANGED,
            &[KEPT_NEWER_LOGIN],
        ),
        (
            "an item the Keychain does not return",
            Now::Login(300),
            Some(FleetCredentialError::Read),
            ITEM_CHANGED,
            &[read_error, KEPT_CHANGED],
        ),
        (
            "an item that is no login",
            Now::Item(r#""echoed-refresh-token""#),
            None,
            ITEM_CHANGED,
            &[NO_LOGIN_SAVED, KEPT_CHANGED],
        ),
        (
            "a login without a usable key",
            Now::Item(
                r#"{"state":"ready","private_key":"echoed-refresh-token","refresh_token":"echoed-refresh-token","access":{"token":"echoed-refresh-token","expires_at_seconds":4000000000}}"#,
            ),
            None,
            ITEM_CHANGED,
            &[NO_LOGIN_SAVED, KEPT_CHANGED],
        ),
        (
            "a login that another program marked as ended",
            Now::Item(
                r#"{"state":"loginRequired","refresh_attempt":"019f0000-0000-7000-8000-00000000b202"}"#,
            ),
            None,
            ITEM_CHANGED,
            &[KEPT_CHANGED],
        ),
        ("nothing", Now::Deleted, None, ITEM_CHANGED, &[KEPT_CHANGED]),
    ];
    for (case, now, unreadable, told, logged) in cases {
        let mut issuer = TestIssuer::new().await;
        let item = FixtureCredential::new();
        secrets.extend(login_secrets(&item.document()));
        let signin = issuer.refresh_routes(item.clone());
        let store = FaultyItem::around(item.clone());
        if let Some(error) = unreadable {
            *store.loads.lock().unwrap() = [
                KeychainFault::None,
                KeychainFault::None,
                KeychainFault::Refuse(error),
            ]
            .into();
        }

        let (seen, changed_to) =
            change_during_a_grant_refusal(&signin, call(&issuer, store), || match now {
                Now::Login(seconds) => Some(replace_item(&item, &signin.log_in_again(seconds))),
                Now::Item(text) => Some(replace_item(&item, text.as_bytes())),
                Now::Deleted => {
                    item.delete();
                    None
                }
            })
            .await;

        assert_eq!(seen, told, "{case}");
        let saved = item.load().unwrap();
        assert!(
            saved.as_ref().map(|item| item.as_slice()) == changed_to.as_deref(),
            "{case}: the refresh changed the item"
        );
        if saved.is_some() {
            secrets.extend(login_secrets(&item.document()));
        }
        expected.push(REFUSED_GRANT);
        expected.extend(logged);
    }
    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn a_changed_item_whose_reading_hangs_is_logged_as_changed() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let mut secrets = login_secrets(&item.document());
    let signin = issuer.refresh_routes(item.clone());
    let store = FaultyItem::around(item.clone());
    let (release, released) = mpsc::channel();
    *store.loads.lock().unwrap() = [
        KeychainFault::None,
        KeychainFault::None,
        KeychainFault::Hang(released),
    ]
    .into();
    let mut client = issuer.client(store.clone());

    let refreshing = async { client.list_workspaces().await.unwrap_err() };
    let ((seen, _), ()) = tokio::join!(
        change_during_a_grant_refusal(&signin, refreshing, || {
            replace_item(&item, &signin.log_in_again(300))
        }),
        async {
            store.hanging.notified().await;
            issuer.clock.advance(REFRESH_BUDGET).unwrap();
        }
    );
    assert_eq!(seen, ITEM_CHANGED);
    drop(release);
    let long = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    assert!(client.drain_refreshes(long).await);

    assert_eq!(
        log.steps(),
        [
            REFUSED_GRANT,
            "load_credential failure_kind=keychain_load_timeout keychain_action=unchanged",
            KEPT_CHANGED,
            "load_credential_late failure_kind=keychain_read_error keychain_action=unchanged",
        ]
    );
    secrets.extend(login_secrets(&item.document()));
    assert_no_secret_logged(&log, &secrets);
}

#[tokio::test]
async fn a_login_issued_for_another_key_logs_a_binding_mismatch() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let saved = store.load().unwrap().unwrap();
    let signin = issuer.refresh_routes(store.clone());
    let claims = fleet_claims(PERSON, &issuer.origin, INITIAL_SECONDS, "another-key");
    let login = json!({
        "access_token":IssuerKey::generate().sign("at+jwt", &claims),
        "token_type":"DPoP",
        "refresh_token":ECHOED,
    });
    signin.refuse_next_refresh(ScriptedRefusal::with_body(
        StatusCode::OK,
        login.to_string(),
    ));

    assert_eq!(
        call(&issuer, store.clone()).await,
        exchange_failed(TokenExchangeError::Binding)
    );
    assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());
    assert_eq!(
        log.steps(),
        ["token_exchange failure_kind=binding_mismatch keychain_action=preserved"]
    );
    assert_no_secret_logged(&log, &login_secrets(&store.document()));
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

    let client = issuer.client(store);
    let machine = "019f0000-0000-7000-8000-00000000c001".parse().unwrap();
    // The caller waits longer than its refresh, so only the refresh waits for this deadline.
    let refresh_deadline = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    let long = issuer.clock.monotonic_now().after(REFRESH_BUDGET * 4);
    let (ended, ()) = tokio::join!(client.mint_tui_gateway_upgrade(&machine, long), async {
        issuer.clock.not_due_check_now(refresh_deadline).await;
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
    });
    assert_eq!(ended.err(), Some(PersonLinkError::Deadline));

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
            REFUSED_GRANT,
            "mark_login_required failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "mark_login_required_late failure_kind=keychain_save_failed keychain_action=failed",
            REFUSED_GRANT,
            "mark_login_required failure_kind=keychain_save_timeout keychain_action=unknown_timeout",
            "mark_login_required_late failure_kind=invalid_grant keychain_action=marked_login_required",
        ]
    );
    assert_no_secret_logged(&log, &secrets);
}

/// What `wait` returned, or `None` while it still waits.
async fn poll_once<Ended>(wait: Pin<&mut impl Future<Output = Ended>>) -> Option<Ended> {
    tokio::select! {
        biased;
        ended = wait => Some(ended),
        () = std::future::ready(()) => None,
    }
}

/// The load before any refresh hangs, as it does behind a Keychain prompt nobody answers.
#[tokio::test]
async fn a_first_load_that_hangs_ends_with_its_caller_and_is_logged_when_it_returns() {
    let log = CapturedLog::install_for_process();
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let mut secrets = login_secrets(&item.document());
    let _signin = issuer.refresh_routes(item.clone());
    let store = FaultyItem::around(item.clone());
    let (release, released) = mpsc::channel();
    *store.loads.lock().unwrap() = [KeychainFault::Hang(released)].into();
    let mut client = issuer.client(store.clone());

    {
        let mut listing = pin!(client.list_workspaces());
        tokio::select! {
            biased;
            _ = &mut listing => panic!("the call ended while its load hung"),
            () = store.hanging.notified() => {}
        }
        issuer.clock.advance(REFRESH_BUDGET).unwrap();
        let ended = poll_once(listing).await;
        let ended = ended.expect("the caller waits for the Keychain past its deadline");
        assert_eq!(ended.err(), Some(PersonLinkError::Deadline));
    }

    // Another caller is served while that load still hangs.
    let machine = "019f0000-0000-7000-8000-00000000c001".parse().unwrap();
    let long = issuer.clock.monotonic_now().after(REFRESH_BUDGET);
    let served = client.mint_tui_gateway_upgrade(&machine, long).await;
    assert_eq!(served.err(), Some(accepted_by_signin()));

    let mut drained = pin!(client.drain_refreshes(long));
    assert_eq!(poll_once(drained.as_mut()).await, None);
    release.send(()).unwrap();
    assert!(drained.await);
    assert_eq!(
        log.steps(),
        [
            "load_credential failure_kind=keychain_load_timeout keychain_action=unchanged",
            SAVED,
            ACCEPTED,
            "load_credential_late failure_kind=keychain_load_timeout keychain_action=unchanged",
        ]
    );
    secrets.extend(login_secrets(&item.document()));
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
    // Usable if it arrived whole and within the size limit.
    let credential = json!({
        "token":ECHOED,
        "url":format!("wss://central.example.invalid/v1/organizations/{ORGANIZATION}/ws/cli"),
    })
    .to_string();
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
        (
            ScriptedRefusal::with_body(StatusCode::OK, format!(r#"{{"token":"{ECHOED}"#)),
            "invalid_mint_response",
        ),
        (
            ScriptedRefusal::cut_off_after(StatusCode::OK, credential.clone()),
            "invalid_mint_response",
        ),
        (
            ScriptedRefusal::with_body(StatusCode::OK, credential + &" ".repeat(64 * 1024)),
            "invalid_mint_response",
        ),
        (ScriptedRefusal::hang_up(), "mint_transport"),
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
