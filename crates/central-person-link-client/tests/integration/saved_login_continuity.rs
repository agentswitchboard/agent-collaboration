//! What each answer to a login refresh does to the saved login. Only Sign-in's
//! `400 invalid_grant` ends it; after anything else the same login still works.
//!
//! These Sign-in fixtures have no Central, so `MintRefused` with `503` means that Sign-in
//! accepted the caller's access token.

use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

use axum::http::StatusCode;
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, MintErrorCode, OAuthTokenError, PersonLinkError,
    RefreshUncertainty, TokenExchangeError,
    test_support::{
        fixture_authority::{EXPIRED_INITIAL_ACCESS, FixtureCredential, INITIAL_SECONDS},
        fixture_signin::TestSignIn,
        hung_successor_save::HungSuccessorSave,
        scripted_refusal::ScriptedRefusal,
    },
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use router_clock::ClockNow;
use serde_json::{Value, json};

use super::{
    detached_refresh::{leave_the_successor_save_running, mint},
    test_issuer::TestIssuer,
};

mod failure_log;

fn accepted_by_signin() -> PersonLinkError {
    PersonLinkError::MintRefused {
        status: StatusCode::SERVICE_UNAVAILABLE,
        error: None,
    }
}

const fn exchange_failed(error: TokenExchangeError) -> PersonLinkError {
    PersonLinkError::Credential(FleetCredentialError::Exchange(error))
}

const fn refused(status: StatusCode, oauth_error: Option<OAuthTokenError>) -> PersonLinkError {
    exchange_failed(TokenExchangeError::Refused {
        status,
        oauth_error,
    })
}

const GRANT_REFUSED: PersonLinkError =
    PersonLinkError::Credential(FleetCredentialError::GrantRefused);
const ALREADY_ENDED: PersonLinkError = PersonLinkError::Credential(
    FleetCredentialError::SignInAgain(RefreshUncertainty::NoSavedSuccessor),
);

fn grant_refusal() -> ScriptedRefusal {
    ScriptedRefusal::naming(StatusCode::BAD_REQUEST, "invalid_grant")
}

/// One command of a new process that shares the saved login.
async fn call(issuer: &TestIssuer, store: &Arc<FixtureCredential>) -> PersonLinkError {
    let mut client = issuer.client(store.clone());
    client.list_workspaces().await.unwrap_err()
}

/// Every answer that does not end the login, with the failure its caller sees.
fn passing_failures() -> Vec<(ScriptedRefusal, PersonLinkError)> {
    let bad_request = StatusCode::BAD_REQUEST;
    let mut failures = vec![
        (bad_request.into(), refused(bad_request, None)),
        (
            ScriptedRefusal::with_body(bad_request, "<html>invalid_grant</html>"),
            refused(bad_request, None),
        ),
        (
            ScriptedRefusal::with_body(bad_request, r#"{"message":"invalid_grant"}"#),
            refused(bad_request, None),
        ),
        // Only an object can name the code, once, and nothing may follow it.
        (
            ScriptedRefusal::with_body(bad_request, r#"["invalid_grant"]"#),
            refused(bad_request, None),
        ),
        (
            ScriptedRefusal::with_body(
                bad_request,
                r#"{"error":"invalid_grant","error":"invalid_grant"}"#,
            ),
            refused(bad_request, None),
        ),
        (
            ScriptedRefusal::with_body(bad_request, r#"{"error":"invalid_grant"} []"#),
            refused(bad_request, None),
        ),
        (
            ScriptedRefusal::with_body(StatusCode::OK, r#"["DPoP","at","rt"]"#),
            exchange_failed(TokenExchangeError::InvalidResponse),
        ),
        (
            ScriptedRefusal::with_body(StatusCode::OK, r#"{"access_token":""}"#),
            exchange_failed(TokenExchangeError::InvalidResponse),
        ),
        (
            ScriptedRefusal::hang_up(),
            exchange_failed(TokenExchangeError::Transport),
        ),
        // Only a 200 can carry a login.
        (
            StatusCode::CREATED.into(),
            refused(StatusCode::CREATED, None),
        ),
        (
            StatusCode::NO_CONTENT.into(),
            refused(StatusCode::NO_CONTENT, None),
        ),
    ];
    for (code, parsed) in [
        ("invalid_dpop_proof", OAuthTokenError::InvalidDpopProof),
        ("invalid_client", OAuthTokenError::InvalidClient),
        ("invalid_request", OAuthTokenError::InvalidRequest),
        ("invalid_target", OAuthTokenError::InvalidTarget),
        (
            "temporarily_unavailable",
            OAuthTokenError::TemporarilyUnavailable,
        ),
        ("slow_down", OAuthTokenError::Other),
    ] {
        failures.push((
            ScriptedRefusal::naming(bad_request, code),
            refused(bad_request, Some(parsed)),
        ));
    }
    // The code counts only on a 400: a proxy's 503 or a 401 cannot end the login by naming it.
    for status in [401, 403, 404, 429, 500, 501, 502, 503, 504, 511] {
        let status = StatusCode::from_u16(status).unwrap();
        failures.push((status.into(), refused(status, None)));
        failures.push((
            ScriptedRefusal::naming(status, "invalid_grant"),
            refused(status, None),
        ));
    }
    failures
}

#[tokio::test]
async fn a_failure_other_than_invalid_grant_leaves_the_login_for_the_next_call() {
    for (answer, failure) in passing_failures() {
        let mut issuer = TestIssuer::new().await;
        let store = FixtureCredential::new();
        let saved = store.load().unwrap().unwrap();
        let signin = issuer.refresh_routes(store.clone());
        signin.refuse_next_refresh(answer.clone());

        assert_eq!(call(&issuer, &store).await, failure, "{answer:?}");
        assert!(
            store.load().unwrap().unwrap().as_slice() == saved.as_slice(),
            "{answer:?} changed the saved login"
        );
        assert_eq!(call(&issuer, &store).await, accepted_by_signin());
        assert!(signin.rotation_saved());
        assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 2);
    }
}

#[tokio::test]
async fn a_refreshed_login_sent_with_another_success_status_is_not_accepted() {
    for status in [
        StatusCode::CREATED,
        StatusCode::ACCEPTED,
        StatusCode::PARTIAL_CONTENT,
    ] {
        let mut issuer = TestIssuer::new().await;
        let store = FixtureCredential::new();
        let saved = store.load().unwrap().unwrap();
        let signin = issuer.refresh_routes(store.clone());
        signin.rewrite_next_refreshed_login(move |login| {
            ScriptedRefusal::with_body(status, login.to_string())
        });

        assert_eq!(call(&issuer, &store).await, refused(status, None));
        assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());

        // Sign-in did rotate, and still takes the saved token for the same successor.
        assert_eq!(call(&issuer, &store).await, accepted_by_signin());
        assert!(signin.rotation_saved());
        let evidence = signin.evidence.lock().unwrap();
        assert_eq!((evidence.refreshes, evidence.replays), (1, 1));
    }
}

/// The list holds a login this client could use, in the order its own fields are declared.
#[tokio::test]
async fn a_refreshed_login_sent_as_a_list_is_not_accepted() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let saved = store.load().unwrap().unwrap();
    let signin = issuer.refresh_routes(store.clone());
    signin.rewrite_next_refreshed_login(|login| {
        let field = |name| login.get(name).unwrap().clone();
        let list = json!([
            field("access_token"),
            field("refresh_token"),
            field("token_type")
        ]);
        ScriptedRefusal::with_body(StatusCode::OK, list.to_string())
    });

    assert_eq!(
        call(&issuer, &store).await,
        exchange_failed(TokenExchangeError::InvalidResponse)
    );
    assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());

    assert_eq!(call(&issuer, &store).await, accepted_by_signin());
    assert!(signin.rotation_saved());
    let evidence = signin.evidence.lock().unwrap();
    assert_eq!((evidence.refreshes, evidence.replays), (1, 1));
}

#[tokio::test]
async fn a_connection_that_drops_after_the_request_leaves_the_login_for_the_next_call() {
    let store = FixtureCredential::new();
    let saved = store.load().unwrap().unwrap();
    let mut dropping = TestIssuer::new().await;
    dropping.hang_up_on_every_request();

    assert_eq!(
        call(&dropping, &store).await,
        exchange_failed(TokenExchangeError::Transport)
    );
    assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());

    let mut issuer = TestIssuer::new().await;
    let signin = issuer.refresh_routes(store.clone());
    assert_eq!(call(&issuer, &store).await, accepted_by_signin());
    assert!(signin.rotation_saved());
}

#[tokio::test]
async fn invalid_grant_ends_the_login_and_its_token_is_not_sent_again() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    signin.refuse_next_refresh(grant_refusal());

    assert_eq!(call(&issuer, &store).await, GRANT_REFUSED);

    let item = store.document();
    let attempt: uuid::Uuid = item["refresh_attempt"].as_str().unwrap().parse().unwrap();
    assert_eq!(attempt.get_version_num(), 7);
    assert_eq!(
        item,
        json!({"state":"loginRequired", "refresh_attempt":attempt.to_string()})
    );
    assert_eq!(call(&issuer, &store).await, ALREADY_ENDED);
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

/// Runs `refreshing` and calls `change` once Sign-in has decided on its refresh, before that
/// answer arrives. Returns what both returned.
async fn change_during_a_refresh<Changed>(
    signin: &TestSignIn,
    refreshing: impl Future<Output = PersonLinkError>,
    change: impl FnOnce() -> Changed,
) -> (PersonLinkError, Changed) {
    let gate = signin.hold_next_refresh();
    tokio::join!(refreshing, async {
        gate.committed.notified().await;
        let changed = change();
        gate.release.notify_one();
        changed
    })
}

/// The same, for a refresh that Sign-in refuses for good.
async fn change_during_a_grant_refusal<Changed>(
    signin: &TestSignIn,
    refreshing: impl Future<Output = PersonLinkError>,
    change: impl FnOnce() -> Changed,
) -> (PersonLinkError, Changed) {
    signin.refuse_next_refresh(grant_refusal());
    change_during_a_refresh(signin, refreshing, change).await
}

/// `codex-router central login` saves a new login while Sign-in refuses the old one's refresh.
/// Returns what the refreshing command saw and the item that login saved.
async fn log_in_during_a_grant_refusal(
    issuer: &TestIssuer,
    signin: &TestSignIn,
    store: &Arc<FixtureCredential>,
    access_seconds: i64,
) -> (PersonLinkError, Vec<u8>) {
    change_during_a_grant_refusal(signin, call(issuer, store), || {
        replace_item(store, &signin.log_in_again(access_seconds))
    })
    .await
}

fn replace_item(store: &FixtureCredential, item: &[u8]) -> Vec<u8> {
    let old = store.load().unwrap();
    store
        .compare_and_save(old.as_ref().map(|old| old.as_slice()), item)
        .unwrap();
    item.to_vec()
}

#[tokio::test]
async fn a_login_saved_while_the_old_one_is_refused_stays_and_serves_that_same_call() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());

    let (seen, newer) = log_in_during_a_grant_refusal(&issuer, &signin, &store, 300).await;

    assert_eq!(seen, accepted_by_signin());
    assert!(store.load().unwrap().unwrap().as_slice() == newer.as_slice());
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

#[tokio::test]
async fn a_login_saved_meanwhile_that_needs_its_own_refresh_is_not_reported_as_ended() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());

    let (seen, newer) = log_in_during_a_grant_refusal(&issuer, &signin, &store, 60).await;

    assert_eq!(
        seen,
        PersonLinkError::Credential(FleetCredentialError::Changed)
    );
    assert!(store.load().unwrap().unwrap().as_slice() == newer.as_slice());
    assert_eq!(call(&issuer, &store).await, accepted_by_signin());
    assert!(signin.rotation_saved());
}

/// The bytes v0.1.279 wrote, its fields in its order.
fn ready_item_from_v0_1_279(login: &FixtureCredential) -> String {
    let item = login.document();
    let saved = |field| item.get(field).and_then(Value::as_str).unwrap();
    format!(
        r#"{{"state":"ready","private_key":"{}","refresh_token":"{}","access":{{"token":"{EXPIRED_INITIAL_ACCESS}","expires_at_seconds":{INITIAL_SECONDS}}}}}"#,
        saved("private_key"),
        saved("refresh_token"),
    )
}

#[tokio::test]
async fn items_saved_by_v0_1_279_are_refreshed_or_ask_for_a_login_as_before() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let fixture_item = store.load().unwrap().unwrap();
    let older = ready_item_from_v0_1_279(&store);
    store
        .compare_and_save(Some(&fixture_item), older.as_bytes())
        .unwrap();

    assert_eq!(call(&issuer, &store).await, accepted_by_signin());
    assert!(signin.rotation_saved());

    // That release wrote this before each refresh, so a crash could leave it behind.
    let refreshed = store.load().unwrap().unwrap();
    let marker =
        r#"{"state":"loginRequired","refresh_attempt":"019f0000-0000-7000-8000-00000000b201"}"#;
    store
        .compare_and_save(Some(&refreshed), marker.as_bytes())
        .unwrap();
    assert_eq!(call(&issuer, &store).await, ALREADY_ENDED);
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

#[tokio::test]
async fn a_token_refused_twice_reports_sign_ins_reason_after_one_replacement() {
    let unauthorized = StatusCode::UNAUTHORIZED;
    for (answer, error) in [
        (
            ScriptedRefusal::naming(unauthorized, "session-required"),
            Some(MintErrorCode::SessionRequired),
        ),
        (
            ScriptedRefusal::naming(unauthorized, "proof-refused"),
            Some(MintErrorCode::ProofRefused),
        ),
        (
            ScriptedRefusal::naming(unauthorized, "organization-refused"),
            Some(MintErrorCode::OrganizationRefused),
        ),
        (
            ScriptedRefusal::naming(unauthorized, "something-new"),
            Some(MintErrorCode::Other),
        ),
        (ScriptedRefusal::with_body(unauthorized, "not JSON"), None),
        (
            ScriptedRefusal::with_body(unauthorized, r#"["session-required"]"#),
            None,
        ),
    ] {
        let mut issuer = TestIssuer::new().await;
        let store = FixtureCredential::new();
        let signin = issuer.refresh_routes(store.clone());
        signin.refuse_next_mints(2, answer);

        assert_eq!(
            call(&issuer, &store).await,
            PersonLinkError::MintRefused {
                status: unauthorized,
                error,
            }
        );
        let evidence = signin.evidence.lock().unwrap();
        // The saved access token had expired: one refresh for that, one replacement.
        assert_eq!((evidence.refreshes, evidence.rejected_mints), (2, 2));
        assert_eq!(store.document()["state"], "ready");
    }
}

/// What a person can tell about a saved login, kept apart from the client's code.
struct LoginModel {
    signed_in: bool,
    /// The key of the latest login. A refresh keeps it; a new login brings its own.
    private_key: Value,
    /// Sign-in rotated the token, and this Mac never saved the successor.
    owed_a_successor: bool,
    refreshes: usize,
    replays: usize,
}

impl LoginModel {
    fn sign_in_answers_the_refresh(&mut self) {
        if self.owed_a_successor {
            self.replays += 1;
        } else {
            self.refreshes += 1;
        }
    }
}

/// The answers that leave the login alone, one group for each the design names on its own.
const RATE_LIMITED: &str = "429 left the login";
const SERVER_ERROR: &str = "5xx left the login";
const PROOF_REFUSED: &str = "invalid_dpop_proof left the login";
const CONNECTION_DROPPED: &str = "a dropped connection left the login";
const OTHER_ANSWER: &str = "another answer left the login";

fn passing_failure_group(failure: &PersonLinkError) -> &'static str {
    let PersonLinkError::Credential(FleetCredentialError::Exchange(error)) = failure else {
        return OTHER_ANSWER;
    };
    match error {
        TokenExchangeError::Transport => CONNECTION_DROPPED,
        TokenExchangeError::Refused {
            oauth_error: Some(OAuthTokenError::InvalidDpopProof),
            ..
        } => PROOF_REFUSED,
        TokenExchangeError::Refused { status, .. } if status.as_u16() == 429 => RATE_LIMITED,
        TokenExchangeError::Refused { status, .. } if status.is_server_error() => SERVER_ERROR,
        _ => OTHER_ANSWER,
    }
}

fn saved_field(store: &FixtureCredential, name: &str) -> Value {
    store.document().get(name).unwrap().clone()
}

/// The saved item is exactly the latest login, or exactly the marker of an ended one.
fn assert_item_matches(model: &LoginModel, store: &FixtureCredential, signin: &TestSignIn) {
    if model.signed_in {
        assert_eq!(saved_field(store, "state"), "ready");
        assert!(
            saved_field(store, "private_key") == model.private_key,
            "the saved key is not the latest login's"
        );
        assert_eq!(signin.rotation_saved(), !model.owed_a_successor);
    } else {
        let attempt = saved_field(store, "refresh_attempt");
        let attempt: uuid::Uuid = attempt.as_str().unwrap().parse().unwrap();
        assert_eq!(attempt.get_version_num(), 7);
        assert_eq!(
            store.document(),
            json!({"state":"loginRequired", "refresh_attempt":attempt.to_string()})
        );
    }
}

const LATE_SAVE: &str = "a refresh that outlived its caller served the next";
const SAVE_TIMEOUT_LATE_COMMIT: &str = "a save that outlived its refresh served the next";
const LOGIN_DURING_ROTATION: &str = "logged in during a refresh that worked";
const LOGIN_DURING_REFUSAL: &str = "logged in during a refresh that ended the old login";

/// The caller gives up first, and its refresh saves the successor within its own 30 s.
async fn give_up_before_the_refresh_ends(
    case: &hegel::TestCase,
    issuer: &TestIssuer,
    signin: &TestSignIn,
    store: &Arc<FixtureCredential>,
    model: &mut LoginModel,
) -> &'static str {
    let machine = "019f0000-0000-7000-8000-00000000c001".parse().unwrap();
    let client = issuer.client(store.clone());
    let mint = |patience| {
        let deadline = issuer.clock.monotonic_now().after(patience);
        client.mint_tui_gateway_upgrade(&machine, deadline)
    };
    let patience = case.draw(gs::integers::<u64>().min_value(1).max_value(29));
    let longer = case.draw(gs::integers::<u64>().max_value(29 - patience));
    let before = store.load().unwrap().unwrap();
    let gate = signin.hold_next_refresh();
    let (gave_up, ()) = tokio::join!(mint(Duration::from_secs(patience)), async {
        gate.committed.notified().await;
        let step = Duration::from_secs(patience);
        issuer.clock.advance(step).unwrap();
    });
    assert_eq!(gave_up.err(), Some(PersonLinkError::Deadline));
    assert!(store.load().unwrap().unwrap().as_slice() == before.as_slice());
    issuer.clock.advance(Duration::from_secs(longer)).unwrap();
    gate.release.notify_one();

    let next = mint(Duration::from_secs(60)).await;
    assert_eq!(next.err(), Some(accepted_by_signin()));
    // Another process finds the successor saved and refreshes nothing.
    assert_eq!(call(issuer, store).await, accepted_by_signin());
    model.sign_in_answers_the_refresh();
    model.owed_a_successor = false;
    LATE_SAVE
}

/// The refresh reaches its own 30 s limit while the Keychain still saves the successor, and
/// the save lands afterwards.
async fn save_after_the_refresh_timed_out(
    case: &hegel::TestCase,
    issuer: &TestIssuer,
    signin: &TestSignIn,
    store: &Arc<FixtureCredential>,
    model: &mut LoginModel,
) -> &'static str {
    let clock = &issuer.clock;
    // At most 209 s more: the successor's access token lasts 300 s and is reused above 60 s.
    let longer = case.draw(gs::integers::<u64>().max_value(209));
    let before = store.load().unwrap().unwrap();
    let attempts = || signin.evidence.lock().unwrap().refresh_attempts;
    let attempts_before = attempts();
    let (hung, release) = HungSuccessorSave::around(store.clone());
    let client = issuer.client(hung.clone());
    leave_the_successor_save_running(&client, clock, &hung).await;
    clock.advance(Duration::from_secs(longer)).unwrap();
    assert!(!hung.refresh_lock_is_free());
    assert!(store.load().unwrap().unwrap().as_slice() == before.as_slice());

    release.send(()).unwrap();
    let next = mint(&client, clock, Duration::from_secs(60)).await;
    assert_eq!(next, accepted_by_signin());
    assert!(signin.rotation_saved());
    // Another process finds the successor saved and refreshes nothing.
    assert_eq!(call(issuer, store).await, accepted_by_signin());
    assert_eq!(attempts(), attempts_before + 1);
    model.sign_in_answers_the_refresh();
    model.owed_a_successor = false;
    SAVE_TIMEOUT_LATE_COMMIT
}

/// `codex-router central login` replaces the login after Sign-in decided on the old one's
/// refresh and before that answer arrives.
async fn log_in_during_a_refresh(
    case: &hegel::TestCase,
    issuer: &TestIssuer,
    signin: &TestSignIn,
    store: &Arc<FixtureCredential>,
    model: &mut LoginModel,
) -> &'static str {
    let old_login_ends = case.draw(gs::booleans());
    let usable_at_once = case.draw(gs::booleans());
    let access_seconds = if usable_at_once { 300 } else { 1 };
    if old_login_ends {
        signin.refuse_next_refresh(grant_refusal());
    } else {
        model.sign_in_answers_the_refresh();
    }
    let (seen, newer) = change_during_a_refresh(signin, call(issuer, store), || {
        replace_item(store, &signin.log_in_again(access_seconds))
    })
    .await;

    if old_login_ends && usable_at_once {
        assert_eq!(seen, accepted_by_signin());
    } else {
        assert_eq!(
            seen,
            PersonLinkError::Credential(FleetCredentialError::Changed)
        );
    }
    assert!(store.load().unwrap().unwrap().as_slice() == newer.as_slice());
    let new_key = saved_field(store, "private_key");
    assert!(new_key != model.private_key, "the new login reused the key");
    model.private_key = new_key;
    model.owed_a_successor = false;

    // Sign-in would refuse the old token now, and that would end the login.
    assert_eq!(call(issuer, store).await, accepted_by_signin());
    if !usable_at_once {
        model.sign_in_answers_the_refresh();
    }
    if old_login_ends {
        LOGIN_DURING_REFUSAL
    } else {
        LOGIN_DURING_ROTATION
    }
}

async fn run_generated_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let failures = passing_failures();
    let mut model = LoginModel {
        signed_in: true,
        private_key: saved_field(&store, "private_key"),
        owed_a_successor: false,
        refreshes: 0,
        replays: 0,
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(8)) {
        // Long past the access token's life, so every call needs a refresh.
        let asleep = case.draw(gs::integers::<u64>().min_value(300).max_value(600_000));
        issuer.clock.advance(Duration::from_secs(asleep)).unwrap();
        let step = case.draw(gs::integers::<u8>().max_value(20));
        let before = store.load().unwrap().unwrap();
        let unchanged = || store.load().unwrap().unwrap().as_slice() == before.as_slice();
        let reached = if step == 0 || (!model.signed_in && step < 5) {
            replace_item(&store, &signin.log_in_again(1));
            let new_key = saved_field(&store, "private_key");
            assert!(new_key != model.private_key, "the new login reused the key");
            model.private_key = new_key;
            let reached = if model.signed_in {
                "logged in over a working login"
            } else {
                "logged in after the login ended"
            };
            model.signed_in = true;
            model.owed_a_successor = false;
            reached
        } else if !model.signed_in {
            assert_eq!(call(&issuer, &store).await, ALREADY_ENDED);
            assert!(unchanged());
            "called after the login ended"
        } else {
            match step {
                1..=4 => {
                    let group = case.draw(gs::sampled_from(vec![
                        RATE_LIMITED,
                        SERVER_ERROR,
                        PROOF_REFUSED,
                        CONNECTION_DROPPED,
                        OTHER_ANSWER,
                    ]));
                    let of_group: Vec<_> = failures
                        .iter()
                        .filter(|(_, failure)| passing_failure_group(failure) == group)
                        .cloned()
                        .collect();
                    let (answer, failure) = case.draw(gs::sampled_from(of_group));
                    signin.refuse_next_refresh(answer);
                    assert_eq!(call(&issuer, &store).await, failure);
                    assert!(unchanged());
                    group
                }
                5 | 6 => {
                    let gate = signin.hold_next_refresh();
                    let (seen, ()) = tokio::join!(call(&issuer, &store), async {
                        gate.committed.notified().await;
                        issuer.clock.advance(Duration::from_secs(30)).unwrap();
                    });
                    assert_eq!(seen, PersonLinkError::Deadline);
                    assert!(unchanged());
                    model.sign_in_answers_the_refresh();
                    model.owed_a_successor = true;
                    "answer lost"
                }
                7 | 8 => {
                    store.refuse_successor.store(true, Ordering::SeqCst);
                    let seen = call(&issuer, &store).await;
                    store.refuse_successor.store(false, Ordering::SeqCst);
                    assert_eq!(
                        seen,
                        PersonLinkError::Credential(FleetCredentialError::Save)
                    );
                    assert!(unchanged());
                    model.sign_in_answers_the_refresh();
                    model.owed_a_successor = true;
                    "successor not saved"
                }
                9 => {
                    signin.refuse_next_refresh(grant_refusal());
                    assert_eq!(call(&issuer, &store).await, GRANT_REFUSED);
                    model.signed_in = false;
                    "login ended"
                }
                10..=12 => {
                    give_up_before_the_refresh_ends(case, &issuer, &signin, &store, &mut model)
                        .await
                }
                13..=15 => {
                    log_in_during_a_refresh(case, &issuer, &signin, &store, &mut model).await
                }
                16..=18 => {
                    save_after_the_refresh_timed_out(case, &issuer, &signin, &store, &mut model)
                        .await
                }
                _ => {
                    assert_eq!(call(&issuer, &store).await, accepted_by_signin());
                    model.sign_in_answers_the_refresh();
                    if std::mem::take(&mut model.owed_a_successor) {
                        "refresh worked after its successor was missed"
                    } else {
                        "refresh worked"
                    }
                }
            }
        };
        let evidence = signin.evidence.lock().unwrap();
        assert_eq!(
            (evidence.refreshes, evidence.replays),
            (model.refreshes, model.replays)
        );
        drop(evidence);
        assert_item_matches(&model, &store, &signin);
        reach.mark(reached);
    }
}

#[test]
fn any_history_of_refresh_answers_ends_the_login_only_when_sign_in_ended_it() {
    let mut reach = ReachTracker::new(&[
        "refresh worked",
        "refresh worked after its successor was missed",
        RATE_LIMITED,
        SERVER_ERROR,
        PROOF_REFUSED,
        CONNECTION_DROPPED,
        OTHER_ANSWER,
        "answer lost",
        "successor not saved",
        "login ended",
        "called after the login ended",
        "logged in after the login ended",
        "logged in over a working login",
        LATE_SAVE,
        SAVE_TIMEOUT_LATE_COMMIT,
        LOGIN_DURING_ROTATION,
        LOGIN_DURING_REFUSAL,
    ]);
    hegel::Hegel::new(|case| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_generated_history(&case, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(128).seed(Some(279)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
