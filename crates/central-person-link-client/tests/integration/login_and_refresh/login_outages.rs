use std::time::Duration;

use axum::{Router, http::StatusCode, routing::post};
use central_person_link_client::{
    DeviceLoginProgress, FleetCredentialStore, FleetLoginError,
    test_support::fixture_authority::FixtureCredential,
};
use router_clock::RuntimeClock;

use super::{DeviceIssuer, Reply, TestIssuer};

#[tokio::test]
async fn repeated_503_until_expiry_leaves_approval_unknown_and_saves_nothing() {
    let mut issuer = TestIssuer::new().await;
    let login = DeviceIssuer::configured(&mut issuer, vec![Reply::Outage; 4], 60, false);
    let store = FixtureCredential::empty();
    let mut client = issuer.client(store.clone());
    let mut notices = Vec::new();
    let result = {
        let operation = client.login_with_progress(|_, _| Ok(()), |notice| notices.push(notice));
        tokio::pin!(operation);
        // Only advance the polling waits. The final request timeouts are
        // shortened by the reply deadline and must not advance the clock.
        let advance_to_expiry = async {
            for seconds in [5, 17, 17, 17, 4] {
                let delay = Duration::from_secs(seconds);
                let due = issuer.clock.monotonic_now().after(delay);
                issuer.clock.not_due_check_now(due).await;
                issuer.clock.advance(delay).unwrap();
            }
        };
        tokio::select! {
            result = &mut operation => result,
            () = advance_to_expiry => operation.await,
        }
    };

    assert_eq!(
        result,
        Err(FleetLoginError::UnreachableUntilExpiry { minutes: 1 })
    );
    assert_eq!(*login.polls.lock().unwrap(), [5, 22, 39, 56]);
    assert_eq!(notices, [DeviceLoginProgress::Unavailable]);
    assert!(store.load().unwrap().is_none());
}

#[tokio::test]
async fn start_503_reports_unavailability_before_showing_instructions() {
    let mut issuer = TestIssuer::new().await;
    issuer.serve(Router::new().route(
        "/api/auth/device/code",
        post(|| async { StatusCode::SERVICE_UNAVAILABLE }),
    ));
    let store = FixtureCredential::empty();
    let mut client = issuer.client(store.clone());
    let mut shown = false;

    let result = client
        .login(|_| {
            shown = true;
            Ok(())
        })
        .await;

    assert_eq!(
        result,
        Err(FleetLoginError::StartUnavailable(
            StatusCode::SERVICE_UNAVAILABLE
        ))
    );
    assert!(!shown);
    assert!(store.load().unwrap().is_none());
}
