//! What a start holds and what ends it, and what becomes of the reasons it leaves.
use super::tests::{Rig, id};
use super::*;
use crate::codex_stand_in_test_support::{Event, drive};
use router_clock::ManualClock;
use switchboard_account_contracts::{
    AccountDirectoryLockPort as _, AccountProfile, HarnessAccountAdapter as _, HarnessAuthMethod,
};

/// How often a sign-in looks whether the account is idle.
const SIGN_IN_LOOK: Duration = Duration::from_millis(500);

async fn account(rig: &Rig, seed: u8) -> AccountProfile {
    let store = rig.accounts.controller().store();
    store.load_profile(id(seed)).await.unwrap().unwrap()
}

fn keep_running(rig: &Rig) -> tokio::task::JoinHandle<Result<(), WorkerPoolError>> {
    let servers = rig.servers.clone();
    tokio::spawn(async move { servers.keep_running(id(3)).await.map(drop) })
}

/// The CLI takes the same lock before it looks at the socket, so it cannot start a login
/// server while this one is not listening yet.
#[tokio::test]
async fn an_accounts_folder_is_locked_until_its_server_answers() {
    let rig = Rig::with_accounts(&[3]).await;
    let account = account(&rig, 3).await;
    let start = keep_running(&rig);
    let mut server = rig.codex.next_server().await;
    assert!(rig.accounts.homes.lock_directory(&account).await.is_err());
    server.listen().await;
    rig.finish(start).await.unwrap().unwrap();
    drop(rig.accounts.homes.lock_directory(&account).await.unwrap());
    rig.servers.shutdown().await;
}

/// The lock is no reason to refuse the account: its own slow start holds it (D204).
#[tokio::test]
async fn a_check_during_a_start_that_takes_longer_than_the_lock_allows_waits_for_the_server() {
    let rig = Rig::with_accounts(&[3]).await;
    let first = keep_running(&rig);
    let mut server = rig.codex.next_server().await;
    let account = account(&rig, 3).await;
    let accounts = rig.accounts.clone();
    let check = tokio::spawn(async move {
        let codex = accounts.codex.clone();
        let check = codex.probe_auth(&account);
        let nobody = Arc::new(tokio::sync::Notify::new());
        let end = switchboard_account_contracts::WaitEnd::OneMinute;
        ProfileLocks::observe_contention(nobody, end, check).await
    });
    for _ in 0..200 {
        let look = rig.clock.monotonic_now() + READY_LOOK;
        rig.clock.not_due_check_now(look).await;
        rig.clock.advance(Duration::from_secs(1)).unwrap();
    }
    assert!(!check.is_finished());
    server.listen().await;
    rig.finish(first).await.unwrap().unwrap();
    rig.finish(check).await.unwrap().unwrap();
    rig.servers.shutdown().await;
}

/// The start waits for another program's lock, up to a minute. A sign-in does not wait for
/// that, and neither does a stop.
#[tokio::test]
async fn a_sign_in_or_a_stop_ends_a_start_that_is_still_preparing() {
    let rig = Rig::with_accounts(&[3]).await;
    let account = account(&rig, 3).await;
    let held = rig.accounts.homes.lock_directory(&account).await.unwrap();
    let begun = rig.clock.monotonic_now();
    let first_retry = begun + Duration::from_millis(100);

    let start = keep_running(&rig);
    rig.clock.not_due_check_now(first_retry).await;
    let servers = rig.servers.clone();
    let change = tokio::spawn(async move { servers.change_login(id(3), Box::pin(async {})).await });
    drive(&rig.clock, SIGN_IN_LOOK, change)
        .await
        .unwrap()
        .unwrap();
    assert!(rig.clock.monotonic_now() < begun + Duration::from_secs(5));
    let refused = start.await.unwrap().unwrap_err().to_string();
    assert!(refused.contains("signing in"), "{refused}");

    let start = keep_running(&rig);
    let retry = rig.clock.monotonic_now() + Duration::from_millis(100);
    rig.clock.not_due_check_now(retry).await;
    // The clock stands still: only the stop itself can end the start.
    rig.servers.shutdown().await;
    assert!(start.await.unwrap().is_err());
    drop(held);
}

/// Nobody who is still connected gets another turn onto a server that was told to stop.
#[tokio::test]
async fn a_server_is_closed_to_new_work_before_it_is_told_to_stop() {
    let rig = Rig::with_accounts(&[3]).await;
    let start = keep_running(&rig);
    let mut server = rig.codex.next_server().await;
    server.listen().await;
    rig.finish(start).await.unwrap().unwrap();
    let gate = rig.servers.pool.live_door_of(id(3)).unwrap().backend.gate;
    let connected = gate.acquire().unwrap();
    let servers = rig.servers.clone();
    let change = tokio::spawn(async move { servers.change_login(id(3), Box::pin(async {})).await });
    server.until(|event| *event == Event::ToldToStop).await;
    assert!(connected.closing().is_cancelled());
    assert!(gate.acquire().is_err());
    change.await.unwrap().unwrap();
    assert!(connected.retirement().is_cancelled());
    rig.servers.shutdown().await;
}

#[tokio::test]
async fn neither_check_of_a_signed_out_account_starts_a_server() {
    let rig = Rig::with_accounts(&[]).await;
    rig.account(3, HarnessAuthMethod::OAuth).await;
    let account = account(&rig, 3).await;
    let codex = &rig.accounts.codex;
    let login = codex.probe_auth(&account).await.unwrap();
    assert!(matches!(
        login,
        switchboard_account_contracts::AuthProbeResult::SignedOut
    ));
    assert!(codex.probe_quota(&account).await.is_err());
    assert_eq!(rig.accounts.codex_door_state(id(3)).unwrap(), None);
    assert!(rig.no_other_server_was_started());
}

/// Two creates at the same time. The second begins, and fails for its own reason, before the
/// first one reads what its checks found.
#[tokio::test]
async fn each_call_reads_only_its_own_reasons() {
    let clock = ManualClock::new("2026-12-26T12:00:00Z".parse().unwrap());
    let later = clock.monotonic_now() + Duration::from_secs(1);
    let first = StartFailures::of(async {
        StartFailures::note(id(3), Some("the first".to_owned()));
        clock.sleep_until(later).await;
    });
    let second = StartFailures::of(async {
        StartFailures::note(id(3), Some("came and went".to_owned()));
        StartFailures::note(id(3), None);
        StartFailures::note(id(4), Some("the second".to_owned()));
        clock.advance(Duration::from_secs(1)).unwrap();
    });
    let (((), first), ((), second)) = tokio::join!(first, second);
    assert_eq!(first, BTreeMap::from([(id(3), "the first".to_owned())]));
    assert_eq!(second, BTreeMap::from([(id(4), "the second".to_owned())]));
}
