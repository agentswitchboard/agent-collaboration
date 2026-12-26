//! How a Host starts the worker of a managed account that has none: it tries again
//! after a failure, tells a waiting caller the program's own reason after the fifth,
//! and is not held up by a start when it stops.
use super::both_harnesses::*;
use super::claude_session_life::{set_status, starts};
use super::claude_startup::{Boot, HostHome, account_folder, prompt_and_wait};
use super::*;
use router_clock::RuntimeClock;

/// A Host with two accounts, and the folder of the second, which is the only one open. No
/// program ran under it yet.
async fn second_account_only(harness: AccountHarnessKind) -> (Boot, AccountProfile, PathBuf) {
    let [first, second] = two_accounts(harness);
    let boot = boot_on(harness, HostHome::new(), &[first.clone(), second.clone()]).await;
    set_status(&boot, &first, ProfileAdminStatus::Disabled).await;
    let folder = account_folder(&boot, &second);
    (boot, second, folder)
}

/// Let the create wait through every pause between two starts, and count the starts.
async fn through_the_pauses(
    boot: &Boot,
    second: &AccountProfile,
    creating: &mut std::pin::Pin<Box<impl Future<Output = Result<Target, String>>>>,
) {
    for (failed, pause) in [1, 2, 4, 8].into_iter().enumerate() {
        let pause = Duration::from_secs(pause);
        let until = boot.clock.monotonic_now() + pause;
        tokio::select! {
            early = &mut *creating => panic!("the create returned in a pause: {early:?}"),
            () = boot.clock.not_due_check_now(until) => {}
        }
        assert_eq!(starts(boot, second).len(), failed + 1);
        boot.clock.advance(pause).unwrap();
    }
}

type Target = collaboration_protocol::SessionRef;

async fn a_create_waits_through_four_crashes(harness: AccountHarnessKind) {
    let (boot, second, folder) = second_account_only(harness).await;
    std::fs::write(folder.join("failing-starts"), "4").unwrap();
    let mut creating = Box::pin(try_create_on(&boot, second.harness));
    through_the_pauses(&boot, &second, &mut creating).await;
    let target = creating.await.unwrap();
    assert_eq!(starts(&boot, &second).len(), 5);
    prompt_and_wait(&boot, &target, &second).await;
    boot.stop().await;
}

async fn a_create_reads_the_reason_of_the_fifth_crash(harness: AccountHarnessKind) {
    let (boot, second, folder) = second_account_only(harness).await;
    std::fs::write(folder.join("failing-starts"), "5").unwrap();
    let mut creating = Box::pin(try_create_on(&boot, second.harness));
    through_the_pauses(&boot, &second, &mut creating).await;
    let reason = creating.await.unwrap_err();
    for part in [
        &format!("{} could not start", harness.display_name()),
        "initialization failed",
        "try again",
    ] {
        assert!(reason.contains(part), "{part}: {reason}");
    }
    assert_eq!(starts(&boot, &second).len(), 5);
    // No timer tries again. The next create does.
    boot.clock.advance(Duration::from_secs(3600)).unwrap();
    assert_eq!(starts(&boot, &second).len(), 5);
    let target = try_create_on(&boot, second.harness).await.unwrap();
    assert_eq!(starts(&boot, &second).len(), 6);
    prompt_and_wait(&boot, &target, &second).await;
    boot.stop().await;
}

/// A create whose program runs and has not answered its handshake yet, one hour long.
async fn a_start_held_for_an_hour(
    boot: &Boot,
    second: &AccountProfile,
    folder: &std::path::Path,
) -> (tokio::task::JoinHandle<bool>, String) {
    std::fs::write(folder.join("hold-start"), []).unwrap();
    let client = boot.client.clone();
    let request = request_on(boot, second.harness).await;
    let creating = tokio::spawn(async move {
        crate::provider_conversation_submission::create_provider_conversation(&client, request)
            .await
            .is_ok()
    });
    wait_for_account_state("the program to hold its start", async || {
        folder.join("start-held").is_file()
    })
    .await;
    boot.clock.advance(Duration::from_secs(3600)).unwrap();
    // A whole request to the same Host gives an answer to the create time to arrive.
    boot.client.list_endpoints().await.unwrap();
    assert!(!creating.is_finished());
    let [pid] = starts(boot, second).try_into().unwrap();
    (creating, pid)
}

/// A managed program may take as long as it needs to become ready (D204).
async fn a_start_of_an_hour_is_one_start(harness: AccountHarnessKind) {
    let (boot, second, folder) = second_account_only(harness).await;
    let (creating, _) = a_start_held_for_an_hour(&boot, &second, &folder).await;
    std::fs::remove_file(folder.join("hold-start")).unwrap();
    assert!(creating.await.unwrap());
    assert_eq!(starts(&boot, &second).len(), 1);
    let target = try_create_on(&boot, second.harness).await.unwrap();
    assert_eq!(starts(&boot, &second).len(), 1);
    prompt_and_wait(&boot, &target, &second).await;
    boot.stop().await;
}

/// The Host stops during that hour: the stop does not wait for the program, it ends it.
async fn a_stop_ends_a_running_start(harness: AccountHarnessKind) {
    let (boot, second, folder) = second_account_only(harness).await;
    let (creating, pid) = a_start_held_for_an_hour(&boot, &second, &folder).await;
    boot.stop().await;
    assert!(!creating.await.unwrap());
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "the program outlived the Host");
}

/// The program of one account never answers its start. The other account's creates and
/// prompts do not wait for it, and it serves its own create once it answers.
async fn a_hanging_start_concerns_its_own_account_only(harness: AccountHarnessKind) {
    let (boot, second, folder) = second_account_only(harness).await;
    let [first, _] = two_accounts(harness);
    let (creating, _) = a_start_held_for_an_hour(&boot, &second, &folder).await;
    set_status(&boot, &first, ProfileAdminStatus::Enabled).await;
    let target = create_on_account(&boot, &first, &second).await;
    prompt_and_wait(&boot, &target, &first).await;
    assert!(!creating.is_finished());
    std::fs::remove_file(folder.join("hold-start")).unwrap();
    assert!(creating.await.unwrap());
    assert_eq!(starts(&boot, &second).len(), 1);
    prompt_and_wait(&boot, &target, &first).await;
    boot.stop().await;
}

macro_rules! on_both_harnesses {
    ($($journey:ident: $claude:ident, $antigravity:ident;)*) => {$(
        #[tokio::test]
        async fn $claude() {
            $journey(AccountHarnessKind::Claude).await;
        }
        #[tokio::test]
        async fn $antigravity() {
            $journey(AccountHarnessKind::Antigravity).await;
        }
    )*};
}
on_both_harnesses! {
    a_create_waits_through_four_crashes:
        a_create_waits_for_a_claude_program_that_crashes_four_times_and_then_starts,
        a_create_waits_for_an_antigravity_program_that_crashes_four_times_and_then_starts;
    a_create_reads_the_reason_of_the_fifth_crash:
        a_create_reads_the_reason_of_a_claude_program_that_crashes_five_times,
        a_create_reads_the_reason_of_an_antigravity_program_that_crashes_five_times;
    a_start_of_an_hour_is_one_start:
        a_claude_program_that_answers_after_an_hour_starts_once_and_serves,
        an_antigravity_program_that_answers_after_an_hour_starts_once_and_serves;
    a_stop_ends_a_running_start:
        a_stop_ends_a_claude_program_that_is_still_starting,
        a_stop_ends_an_antigravity_program_that_is_still_starting;
    a_hanging_start_concerns_its_own_account_only:
        a_hanging_claude_start_concerns_its_own_account_only,
        a_hanging_antigravity_start_concerns_its_own_account_only;
}
