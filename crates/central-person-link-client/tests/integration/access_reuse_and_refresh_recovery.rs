//! Reusing the saved access token, serializing refreshes, and keeping the saved
//! login usable when a refresh never reached Sign-in.
//!
//! Except for the rejected-access journey, these Sign-in fixtures have no Central,
//! so a CLI-token request that passes every access-token check is answered `503`:
//! `MintRefused(503)` means the caller got past credential acquisition and Sign-in
//! accepted its access token.

use std::{fs::File, sync::Arc, time::Duration};

use axum::http::StatusCode;
use central_link_protocol::person_link_rpc::OrganizationWorkspaceListEntry;
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, PersonLinkError, RefreshUncertainty,
    TokenExchangeError,
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use router_clock::{ManualClock, RuntimeClock};
use tokio::net::TcpListener;
use workspace_ids::WorkspaceId;

use super::{owner_signin_on_central::OwnerSignInOnCentral, test_issuer::TestIssuer};
use central_person_link_client::test_support::fixture_authority::{
    FixtureCredential, INITIAL_SECONDS,
};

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
    let unchanged = store.load().unwrap().unwrap();
    assert!(unchanged.bytes.as_slice() == original.bytes.as_slice());
    assert_eq!(unchanged.observed_label, original.observed_label);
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
    let restored = store.load().unwrap().unwrap();
    assert!(restored.bytes.as_slice() == original.bytes.as_slice());
    assert_eq!(restored.observed_label, original.observed_label);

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

/// Workspace IDs in the order Central listed them.
fn workspace_ids(rows: &[OrganizationWorkspaceListEntry]) -> Vec<WorkspaceId> {
    rows.iter()
        .map(|row| row.workspace.workspace_id.clone())
        .collect()
}

/// This journey runs against a real Tokio Central, so each client below that
/// returns `Ok` minted a CLI credential, opened its person socket and listed.
/// Every client shares the relay's one fixture login item.
#[tokio::test]
async fn a_rejected_access_token_is_replaced_once_and_a_second_rejection_is_returned() {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
    ));
    let fixture = OwnerSignInOnCentral::start(clock).await;
    let relay = &fixture.signin.relay;
    // (refreshes, rejected mints, successful mints, socket upgrades)
    let counts = || {
        let evidence = relay.evidence.lock().unwrap();
        (
            evidence.refreshes,
            evidence.rejected_mints,
            evidence.mints,
            evidence.upgrades,
        )
    };
    let created = {
        let mut client = fixture.signin.client();
        let name = WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap();
        let description =
            WorkspaceCreateDescription::try_from("Refresh replacement journey".to_owned()).unwrap();
        let CreateOrganizationWorkspaceResult::Created { workspace } =
            client.create_workspace(name, description).await.unwrap()
        else {
            panic!("the fixture workspace must be created");
        };
        let listed = workspace_ids(&client.list_workspaces().await.unwrap());
        assert!(listed.contains(&workspace.workspace_id));
        listed
    };
    assert_eq!(counts(), (1, 0, 1, 1));

    // Sign-in refuses the saved access token once: one refresh, then the second
    // mint's credential opens a new socket and Central answers the listing.
    relay.reject_next_access_tokens(1);
    let replaced = fixture.signin.client().list_workspaces().await.unwrap();
    assert_eq!(workspace_ids(&replaced), created);
    assert_eq!(counts(), (2, 1, 2, 2));

    // The replacement was saved: the next client reuses it without refreshing.
    let reused = fixture.signin.client().list_workspaces().await.unwrap();
    assert_eq!(workspace_ids(&reused), created);
    assert_eq!(counts(), (2, 1, 3, 3));

    // The replacement is refused too: that second refusal is returned, not retried.
    relay.reject_next_access_tokens(2);
    let rejected_twice = fixture.signin.client().list_workspaces().await;
    assert_eq!(
        rejected_twice.unwrap_err(),
        PersonLinkError::MintRefused(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(counts(), (3, 3, 3, 3));

    // The saved login stays ready: a later client lists with the last replacement.
    let after = fixture.signin.client().list_workspaces().await.unwrap();
    assert_eq!(workspace_ids(&after), created);
    assert_eq!(counts(), (3, 3, 4, 4));
    fixture.close().await;
}
