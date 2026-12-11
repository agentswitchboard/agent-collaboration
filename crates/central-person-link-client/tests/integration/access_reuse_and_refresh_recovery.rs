//! Reusing the saved access token, serializing refreshes, and keeping the saved
//! login usable when a refresh never reached Sign-in.
//!
//! These Sign-in fixtures have no Central, so a CLI-token request that passes every
//! access-token check is answered `503`: `MintRefused(503)` means the caller got
//! past credential acquisition and Sign-in accepted its access token.

use std::{fs::File, time::Duration};

use axum::http::StatusCode;
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, PersonLinkError, RefreshUncertainty,
    TokenExchangeError,
};
use router_clock::RuntimeClock;
use tokio::net::TcpListener;

use super::test_issuer::TestIssuer;
use central_person_link_client::test_support::fixture_authority::FixtureCredential;

fn accepted_by_signin() -> PersonLinkError {
    PersonLinkError::MintRefused(StatusCode::SERVICE_UNAVAILABLE)
}

fn sign_in_again(reason: RefreshUncertainty) -> PersonLinkError {
    PersonLinkError::Credential(FleetCredentialError::SignInAgain(reason))
}

#[tokio::test]
async fn a_saved_access_token_is_reused_until_its_last_minute_without_refreshing() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let attempts = || signin.evidence.lock().unwrap().refresh_attempts;

    let first = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(first.unwrap_err(), accepted_by_signin());
    assert_eq!(attempts(), 1);

    // A new process reads the item Sign-in's access token was saved into.
    let second = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(second.unwrap_err(), accepted_by_signin());
    assert_eq!(attempts(), 1);

    // The token expires 300 s after issue; 61 s remain, more than the margin.
    issuer.clock.advance(Duration::from_secs(239)).unwrap();
    let outside_margin = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(outside_margin.unwrap_err(), accepted_by_signin());
    assert_eq!(attempts(), 1);

    // Exactly 60 s remain: not more than the margin, so it is replaced.
    issuer.clock.advance(Duration::from_secs(1)).unwrap();
    let inside_margin = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(inside_margin.unwrap_err(), accepted_by_signin());
    assert_eq!(attempts(), 2);
    assert_eq!(store.document()["state"], "ready");
}

/// Takes the item's refresh lock the way another process would: a separate open file.
fn hold_refresh_lock(store: &FixtureCredential) -> File {
    let path = store.refresh_lock_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let held = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .unwrap();
    held.lock().unwrap();
    held
}

#[tokio::test]
async fn a_saved_access_token_is_used_while_another_process_holds_the_refresh_lock() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let saved = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(saved.unwrap_err(), accepted_by_signin());
    let held = hold_refresh_lock(&store);

    // This clock never moves, so a cache hit that waited for the lock would never
    // return; the runner's case timeout bounds that failure.
    let reused = issuer.client(store.clone()).list_workspaces().await;

    assert_eq!(reused.unwrap_err(), accepted_by_signin());
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
    drop(held);
}

#[tokio::test]
async fn a_refresh_that_cannot_take_the_lock_by_its_deadline_changes_nothing() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let original = store.load().unwrap().unwrap();
    let signin = issuer.refresh_routes(store.clone());
    let held = hold_refresh_lock(&store);
    let mut client = issuer.client(store.clone());
    // The person call's 30 s budget starts at this unmoved manual instant.
    let deadline = issuer.clock.monotonic_now().after(Duration::from_secs(30));

    let (result, ()) = tokio::join!(client.list_workspaces(), async {
        // With the saved access token expired, the first wait on the call
        // deadline is the wait for the refresh lock.
        issuer.clock.not_due_check_now(deadline).await;
        issuer.clock.advance(Duration::from_secs(30)).unwrap();
    });

    assert_eq!(result.unwrap_err(), PersonLinkError::Deadline);
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 0);
    assert!(store.load().unwrap().unwrap().as_slice() == original.as_slice());
    drop(held);
}

#[tokio::test]
async fn overlapping_clients_with_an_expired_access_token_refresh_once_and_all_proceed() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    let mut first = issuer.client(store.clone());
    let mut second = issuer.client(store.clone());
    let mut third = issuer.client(store.clone());

    let (first, second, third, ()) = tokio::join!(
        first.list_workspaces(),
        second.list_workspaces(),
        third.list_workspaces(),
        async {
            // Sign-in has rotated the token; the refreshing client's marker is saved.
            gate.committed.notified().await;
            assert_eq!(store.document()["state"], "loginRequired");
            gate.release.notify_one();
        },
    );

    for result in [first, second, third] {
        assert_eq!(result.unwrap_err(), accepted_by_signin());
    }
    let evidence = signin.evidence.lock().unwrap();
    assert_eq!((evidence.refresh_attempts, evidence.refreshes), (1, 1));
    assert_eq!(store.document()["state"], "ready");
}

#[tokio::test]
async fn a_refresh_that_never_reached_signin_keeps_the_saved_login() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let original = store.load().unwrap().unwrap();
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unreachable = format!("https://{}", closed.local_addr().unwrap());
    drop(closed);

    let result = issuer
        .client_at(&unreachable, store.clone())
        .list_workspaces()
        .await;

    assert_eq!(
        result.unwrap_err(),
        PersonLinkError::Credential(FleetCredentialError::Exchange(
            TokenExchangeError::Unreached
        ))
    );
    assert!(store.load().unwrap().unwrap().as_slice() == original.as_slice());

    let signin = issuer.refresh_routes(store.clone());
    let recovered = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(recovered.unwrap_err(), accepted_by_signin());
    assert_eq!(signin.evidence.lock().unwrap().refreshes, 1);
    assert_eq!(store.document()["state"], "ready");
}

#[tokio::test]
async fn a_refused_refresh_still_asks_for_a_new_login() {
    for status in [StatusCode::BAD_REQUEST, StatusCode::UNAUTHORIZED] {
        let mut issuer = TestIssuer::new().await;
        let store = FixtureCredential::new();
        let signin = issuer.refresh_routes(store.clone());
        signin.refuse_next_refresh(status);

        let result = issuer.client(store.clone()).list_workspaces().await;

        assert_eq!(
            result.unwrap_err(),
            sign_in_again(RefreshUncertainty::Exchange(TokenExchangeError::Refused(
                status
            )))
        );
        assert_eq!(
            issuer.client(store).list_workspaces().await.unwrap_err(),
            sign_in_again(RefreshUncertainty::NoSavedSuccessor)
        );
        assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
    }
}

#[tokio::test]
async fn a_rejected_access_token_is_replaced_once_and_a_second_rejection_is_returned() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let counts = || {
        let evidence = signin.evidence.lock().unwrap();
        (evidence.refreshes, evidence.rejected_mints)
    };
    let saved = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(saved.unwrap_err(), accepted_by_signin());
    assert_eq!(counts(), (1, 0));

    signin.reject_next_access_tokens(1);
    let replaced = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(replaced.unwrap_err(), accepted_by_signin());
    assert_eq!(counts(), (2, 1));

    signin.reject_next_access_tokens(2);
    let rejected_twice = issuer.client(store.clone()).list_workspaces().await;
    assert_eq!(
        rejected_twice.unwrap_err(),
        PersonLinkError::MintRefused(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(counts(), (3, 3));
    assert_eq!(store.document()["state"], "ready");
}
