//! A create that loses its program, or whose account folder is in use: what is left of it,
//! and what the owner's next request meets.
use super::antigravity_session_life::stored_session;
use super::both_harnesses::*;
use super::claude_session_life::{active, load, starts};
use super::claude_startup::{HostHome, prompt_and_wait};
use super::*;
use router_clock::RuntimeClock as _;

/// The program dies after the agent named the session, which has its place and its row by
/// then. The create fails and leaves no place behind: the session is not "being loaded",
/// and the next load opens it on its account.
async fn a_create_that_loses_its_program_leaves_no_place(harness: AccountHarnessKind) {
    let [profile, _] = two_accounts(harness);
    let boot = boot_on(harness, HostHome::new(), std::slice::from_ref(&profile)).await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    accounts.hold_create_until_commands_for_test();
    let request = request_on(&boot, harness).await;
    let mut creating = Box::pin(
        crate::provider_conversation_submission::create_provider_conversation(
            &boot.client,
            request,
        ),
    );
    let mut stored = None;
    tokio::select! {
        early = &mut creating => panic!("the held create returned: {early:?}"),
        () = wait_for_account_state("the create to store its session", async || {
            stored = stored_session(&boot, &profile).await;
            stored.is_some()
        }) => {}
    }
    let (target, account) = stored.unwrap();
    assert_eq!(account, Some(String::from(profile.profile_id)));
    kill_program(&boot, &profile).await;
    accounts.release_held_create_for_test();
    assert!(creating.await.is_err());
    assert_eq!(active(&boot, &profile), 0);

    after_the_crash_pause(&boot.clock, load(&boot, &target))
        .await
        .unwrap();
    assert_eq!(active(&boot, &profile), 1);
    assert_eq!(starts(&boot, &profile).len(), 2);
    prompt_and_wait(&boot, &target, &profile).await;
    boot.stop().await;
}

#[tokio::test]
async fn a_claude_create_that_loses_its_program_leaves_no_place() {
    a_create_that_loses_its_program_leaves_no_place(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_create_that_loses_its_program_leaves_no_place() {
    a_create_that_loses_its_program_leaves_no_place(AccountHarnessKind::Antigravity).await;
}

/// The account's folder is in use, as while its login is refreshed. The create waits for
/// it and is served. Nothing counts as a crash.
async fn a_create_waits_for_a_busy_account_folder(harness: AccountHarnessKind) {
    let [profile, _] = two_accounts(harness);
    let boot = boot_on(harness, HostHome::new(), std::slice::from_ref(&profile)).await;
    let busy = hold_folder(&boot, &profile);
    let mut creating = Box::pin(try_create_on(&boot, harness));
    let look = Duration::from_millis(100);
    tokio::select! {
        early = &mut creating => panic!("the create did not wait: {early:?}"),
        () = boot.clock.not_due_check_now(boot.clock.monotonic_now() + look) => {}
    }
    assert!(starts(&boot, &profile).is_empty());
    drop(busy);
    // Only the look for the folder is due. A pause after a crash would be longer.
    boot.clock.advance(look).unwrap();
    let target = creating.await.unwrap();
    assert_eq!(starts(&boot, &profile).len(), 1);
    prompt_and_wait(&boot, &target, &profile).await;
    boot.stop().await;
}

#[tokio::test]
async fn a_claude_create_waits_for_a_busy_account_folder() {
    a_create_waits_for_a_busy_account_folder(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_create_waits_for_a_busy_account_folder() {
    a_create_waits_for_a_busy_account_folder(AccountHarnessKind::Antigravity).await;
}
