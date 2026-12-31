use std::{
    future::{Future, poll_fn},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_person_link_client::{
    DeviceLoginProgress as Progress, FleetCredentialError, FleetCredentialStore, FleetLoginError,
    PersonLinkError, TokenExchangeError,
    test_support::{
        fixture_authority::{FixtureCredential, INITIAL_SECONDS, decode_segment},
        fixture_signin::TestSignIn,
    },
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;

use super::{PERSON, test_issuer::TestIssuer};
use device_issuer::{DeviceIssuer, Reply};

mod device_issuer;
mod login_outages;
mod save_attempts;
use save_attempts::SaveAttempts;

/// Advance only the next expected cadence or save pause. Leave HTTP request
/// timeouts alone so the real TLS peer can answer at the current manual instant.
async fn drive<T>(
    clock: &ManualClock,
    future: impl Future<Output = T>,
    delays: &[u64],
    mut before_advance: impl FnMut(usize),
) -> T {
    let mut future = std::pin::pin!(future);
    let mut steps = delays.iter().enumerate();
    poll_fn(|cx| {
        let result = future.as_mut().poll(cx);
        if result.is_ready() {
            assert!(steps.next().is_none(), "operation omitted a wait");
        } else if let [wait] = clock.active_waits().as_slice() {
            let pause = wait
                .deadline
                .saturating_duration_since(clock.monotonic_now());
            if pause != Duration::from_secs(30) {
                let (index, seconds) = steps.next().unwrap();
                assert_eq!(pause, Duration::from_secs(*seconds));
                before_advance(index);
                clock.advance(pause).unwrap();
            }
        }
        result
    })
    .await
}

#[tokio::test]
async fn device_wire_and_fresh_proofs_survive_slow_down_and_outage() {
    let mut issuer = TestIssuer::new().await;
    let login = DeviceIssuer::start(
        &mut issuer,
        vec![
            Reply::Error("authorization_pending"),
            Reply::Error("slow_down"),
            Reply::Outage,
            Reply::Outage,
            Reply::Error("authorization_pending"),
            Reply::Approved,
        ],
    );
    let store = FixtureCredential::empty();
    let mut client = issuer.client(store.clone());
    let mut messages = Vec::new();
    let mut shown = false;
    let operation = client.login_with_progress(
        |instructions, lifetime| {
            shown = true;
            assert_eq!(
                instructions.verification_uri.as_str(),
                format!("{}/device", issuer.origin)
            );
            assert!(instructions.user_code == "TEST-ONLY");
            assert_eq!(lifetime, Duration::from_secs(600));
            Ok(())
        },
        |message| messages.push(message),
    );

    let result = drive(&issuer.clock, operation, &[5, 5, 10, 17, 17, 10], |_| {}).await;

    assert_eq!(result, Ok(()));
    assert!(shown);
    assert_eq!(messages, [Progress::Unavailable, Progress::Recovered]);
    assert_eq!(*login.polls.lock().unwrap(), [5, 10, 20, 37, 54, 64]);
    assert!(store.refresh_matches(&login.refresh));
    let document = store.document();
    let pkcs8 = URL_SAFE_NO_PAD
        .decode(document["private_key"].as_str().unwrap())
        .unwrap();
    let key = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        &pkcs8,
        &SystemRandom::new(),
    )
    .unwrap();
    assert!(login.proof_key.lock().unwrap().as_deref() == Some(key.public_key().as_ref()));
}

#[tokio::test]
async fn login_replaces_an_item_this_build_cannot_read_with_one_that_caches_the_access_token() {
    let older_ready =
        json!({"state":"ready", "private_key":"older-key", "refresh_token":"older-refresh"});
    for unreadable in [older_ready, json!({"state":"retired"})] {
        let mut issuer = TestIssuer::new().await;
        let login = DeviceIssuer::start(&mut issuer, vec![Reply::Approved]);
        let store = FixtureCredential::empty();
        store
            .compare_and_save(None, &serde_json::to_vec(&unreadable).unwrap())
            .unwrap();
        let mut client = issuer.client(store.clone());
        assert_eq!(
            client.list_workspaces().await.unwrap_err(),
            PersonLinkError::Credential(FleetCredentialError::InvalidStoredCredential)
        );

        let result = drive(&issuer.clock, client.login(|_| Ok(())), &[5], |_| {}).await;

        assert_eq!(result, Ok(()));
        let document = store.document();
        assert_eq!(document["state"], "ready");
        assert!(store.refresh_matches(&login.refresh));
        let access = &document["access"];
        let token = access["token"].as_str().unwrap();
        let claims = decode_segment(token.split('.').nth(1).unwrap()).unwrap();
        assert_eq!(access["expires_at_seconds"], claims["exp"]);
        assert_eq!(access["expires_at_seconds"], INITIAL_SECONDS + 5 + 300);
    }
}

#[tokio::test]
async fn login_waiting_for_approval_cannot_overwrite_a_newer_item() {
    let mut issuer = TestIssuer::new().await;
    let login = DeviceIssuer::start(&mut issuer, vec![Reply::Approved]);
    let store = FixtureCredential::new();
    let newer = FixtureCredential::new().load().unwrap().unwrap();
    let initial = store.load().unwrap().unwrap();
    let observed = SaveAttempts::observe(store.clone());
    let mut client = issuer.client(observed.clone());
    let operation = client.login(|_| {
        store.compare_and_save(Some(&initial), &newer).unwrap();
        Ok(())
    });
    let result = drive(&issuer.clock, operation, &[5], |_| {}).await;
    assert_eq!(*login.polls.lock().unwrap(), [5]);
    observed.assert_attempts(1, Some(&initial));
    assert!(store.load().unwrap().unwrap().as_slice() == newer.as_slice());
    assert_eq!(
        result,
        Err(FleetLoginError::Credential(FleetCredentialError::Changed))
    );
}

#[tokio::test]
async fn two_keychain_failures_retry_the_save_without_redeeming_again() {
    let mut issuer = TestIssuer::new().await;
    let login = DeviceIssuer::start(&mut issuer, vec![Reply::Approved]);
    let store = FixtureCredential::empty();
    store.refuse_successor.store(true, Ordering::SeqCst);
    let observed = SaveAttempts::observe(store.clone());
    let mut client = issuer.client(observed.clone());
    let mut progress = Vec::new();
    let operation = client.login_with_progress(|_, _| Ok(()), |notice| progress.push(notice));
    let result = drive(&issuer.clock, operation, &[5, 1, 2], |index| {
        assert!(store.load().unwrap().is_none());
        observed.assert_attempts(index, None);
        if index == 2 {
            store.refuse_successor.store(false, Ordering::SeqCst);
        }
    })
    .await;

    assert_eq!(result, Ok(()));
    observed.assert_attempts(3, None);
    assert_eq!(progress, [Progress::RetryingSave]);
    assert_eq!(*login.polls.lock().unwrap(), [5]);
    assert!(store.refresh_matches(&login.refresh));
}

#[tokio::test]
async fn untrusted_address_is_never_shown_and_local_expiry_sends_no_poll() {
    for wrong_origin in [true, false] {
        let mut issuer = TestIssuer::new().await;
        let login = DeviceIssuer::configured(&mut issuer, vec![], 4, wrong_origin);
        let store = FixtureCredential::empty();
        let mut client = issuer.client(store.clone());
        let mut shown = false;
        let operation = client.login(|_| {
            shown = true;
            Ok(())
        });
        let delays: &[u64] = if wrong_origin { &[] } else { &[4] };
        let result = drive(&issuer.clock, operation, delays, |_| {}).await;
        assert_eq!(shown, !wrong_origin);
        assert_eq!(
            result,
            Err(if wrong_origin {
                FleetLoginError::InvalidDeviceResponse
            } else {
                FleetLoginError::Expired { minutes: 0 }
            })
        );
        assert!(login.polls.lock().unwrap().is_empty());
        assert!(store.load().unwrap().is_none());
    }
}

#[tokio::test]
async fn terminal_poll_replies_never_install_a_credential() {
    let exchange = |e| FleetLoginError::Credential(FleetCredentialError::Exchange(e));
    for (reply, error) in [
        (Reply::Error("access_denied"), FleetLoginError::Denied),
        (
            Reply::Error("expired_token"),
            FleetLoginError::Expired { minutes: 10 },
        ),
        (
            Reply::Error("invalid_grant"),
            FleetLoginError::Refused("invalid_grant"),
        ),
        (
            Reply::Error("invalid_dpop_proof"),
            FleetLoginError::ProofRefused,
        ),
        (
            Reply::OtherOrganization,
            exchange(TokenExchangeError::Binding),
        ),
        (Reply::OtherKey, exchange(TokenExchangeError::Binding)),
        (
            Reply::Oversized,
            exchange(TokenExchangeError::InvalidResponse),
        ),
    ] {
        let mut issuer = TestIssuer::new().await;
        let login = DeviceIssuer::start(&mut issuer, vec![reply]);
        let store = FixtureCredential::empty();
        let mut client = issuer.client(store.clone());

        let result = drive(&issuer.clock, client.login(|_| Ok(())), &[5], |_| {}).await;

        assert_eq!(result, Err(error));
        assert_eq!(*login.polls.lock().unwrap(), [5]);
        assert!(store.load().unwrap().is_none());
    }
}

#[tokio::test]
async fn lost_poll_answer_then_invalid_grant_reports_uncertainty() {
    for reason in ["invalid_grant", "invalid_dpop_proof"] {
        let mut issuer = TestIssuer::new().await;
        let login = DeviceIssuer::start(&mut issuer, vec![Reply::Lost, Reply::Error(reason)]);
        let store = FixtureCredential::empty();
        let mut client = issuer.client(store.clone());

        let (result, ()) = tokio::join!(
            drive(&issuer.clock, client.login(|_| Ok(())), &[5, 5], |_| {}),
            async {
                login.withheld.notified().await;
                issuer.clock.advance(Duration::from_secs(30)).unwrap();
            }
        );
        login.release.notify_one();
        assert_eq!(result, Err(FleetLoginError::AnswerLost(reason)));
        assert_eq!(*login.polls.lock().unwrap(), [5, 40]);
        assert!(store.load().unwrap().is_none());
    }
}

#[tokio::test]
async fn wrong_organization_or_key_on_refresh_keeps_the_saved_login() {
    for reply in [Reply::OtherOrganization, Reply::OtherKey] {
        let mut issuer = TestIssuer::new().await;
        let login = DeviceIssuer::start(&mut issuer, vec![reply]);
        let store = FixtureCredential::new();
        let saved = store.load().unwrap().unwrap();

        let result = issuer.client(store.clone()).list_workspaces().await;

        assert_eq!(
            result.unwrap_err(),
            PersonLinkError::Credential(FleetCredentialError::Exchange(
                TokenExchangeError::Binding
            ))
        );
        assert_eq!(*login.polls.lock().unwrap(), [0]);
        assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());
    }
}

#[tokio::test]
async fn a_refresh_answer_lost_at_the_deadline_is_asked_for_again_by_the_next_process() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let saved = store.load().unwrap().unwrap();
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    let mut client = issuer.client(store.clone());

    let (result, ()) = tokio::join!(client.list_workspaces(), async {
        gate.committed.notified().await;
        assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());
        issuer.clock.advance(Duration::from_secs(31)).unwrap();
    });

    assert_eq!(result.unwrap_err(), PersonLinkError::Deadline);
    assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());
    assert_next_process_gets_the_same_successor(&issuer, &signin, store).await;
}

#[tokio::test]
async fn a_successor_the_keychain_refuses_is_asked_for_again_by_the_next_process() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let saved = store.load().unwrap().unwrap();
    store.refuse_successor.store(true, Ordering::SeqCst);
    let signin = issuer.refresh_routes(store.clone());

    let result = issuer.client(store.clone()).list_workspaces().await;

    assert_eq!(
        result.unwrap_err(),
        PersonLinkError::Credential(FleetCredentialError::Save)
    );
    assert!(store.load().unwrap().unwrap().as_slice() == saved.as_slice());
    store.refuse_successor.store(false, Ordering::SeqCst);
    assert_next_process_gets_the_same_successor(&issuer, &signin, store).await;
}

#[tokio::test]
async fn stale_refresh_successor_cannot_replace_a_newer_login() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    let newer = FixtureCredential::new().load().unwrap().unwrap();
    let mut client = issuer.client(store.clone());

    let (result, ()) = tokio::join!(client.list_workspaces(), async {
        gate.committed.notified().await;
        let loaded = store.load().unwrap().unwrap();
        store.compare_and_save(Some(&loaded), &newer).unwrap();
        gate.release.notify_one();
    });

    assert!(store.load().unwrap().unwrap().as_slice() == newer.as_slice());
    assert_eq!(
        result.unwrap_err(),
        PersonLinkError::Credential(FleetCredentialError::Changed)
    );
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

/// Sign-in rotated once; this process sends the old token again, is given that rotation's
/// successor, saves it and mints with it.
async fn assert_next_process_gets_the_same_successor(
    issuer: &TestIssuer,
    signin: &TestSignIn,
    store: Arc<FixtureCredential>,
) {
    let next = issuer.client(store).list_workspaces().await;
    assert_eq!(
        next.unwrap_err(),
        PersonLinkError::MintRefused {
            status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
            error: None,
        }
    );
    assert!(signin.rotation_saved());
    let evidence = signin.evidence.lock().unwrap();
    assert_eq!((evidence.refreshes, evidence.replays), (1, 1));
}
