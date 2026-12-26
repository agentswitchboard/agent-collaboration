//! Antigravity sessions on managed accounts: one program for each account, from the first
//! account after a start through a Host restart, and beside the sessions of the older pool.
use super::antigravity_provider_binding::{Agent, antigravity_profile, boot, boot_in, owner};
use super::claude_session_life::{active, close, load, set_status, starts};
use super::claude_startup::{
    Boot, HostHome, claude_profile, create_request_on, human, prompt_and_wait, turns_under,
};
use super::closed_sessions::{refused_everywhere, save_state};
use super::*;
use collaboration_protocol::{ConversationCreateOutcome, SessionRef as Target};
use router_clock::RuntimeClock as _;
use switchboard_session_store_contracts::{SessionCommandRefusal, SessionDesiredState};

pub(super) async fn try_create(boot: &Boot) -> Result<Target, String> {
    let request = create_request_on(&boot.client, &boot.root, "antigravity-local", human()).await;
    let created = crate::provider_conversation_submission::create_provider_conversation(
        &boot.client,
        request,
    )
    .await
    .map_err(|error| format!("{error:?}"))?;
    match created {
        ConversationCreateOutcome::Created { target, .. }
        | ConversationCreateOutcome::CreatedWithoutSettings { target, .. } => Ok(target),
        ConversationCreateOutcome::Pending { .. } => Err("pending create".to_owned()),
    }
}

/// With accounts on, the session's row holds no id of the older account pool. It is
/// a valid row: the create succeeds, and the next run of the Host loads the session.
#[tokio::test]
async fn a_managed_session_is_created_and_loads_again_after_a_restart() {
    let profile = antigravity_profile(3, owner());
    let first = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::KeepsSessions,
    )
    .await;
    assert!(first.available);
    let target = try_create(&first).await.unwrap();

    let home = first.stop().await;
    let second = boot_in(home, true, &[], Some(owner()), Agent::KeepsSessions).await;
    assert!(second.available);
    load(&second, &target).await.unwrap();
    prompt_and_wait(&second, &target, &profile).await;
    second.runtime.shutdown().await.unwrap();
}

fn pair() -> [AccountProfile; 2] {
    let mut second = antigravity_profile(4, owner());
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    [antigravity_profile(3, owner()), second]
}

/// Create on `profile` by closing `other` while the create selects.
async fn create_on(boot: &Boot, profile: &AccountProfile, other: &AccountProfile) -> Target {
    set_status(boot, other, ProfileAdminStatus::Disabled).await;
    let target = try_create(boot).await.unwrap();
    set_status(boot, other, ProfileAdminStatus::Enabled).await;
    assert_eq!(pinned(boot, &target).await, Some(profile.profile_id));
    target
}

async fn pinned(boot: &Boot, target: &Target) -> Option<AccountProfileId> {
    let accounts = boot.runtime.harness_accounts().unwrap();
    let session = SessionRef {
        machine_id: accounts.enrolled_machine_for_test().clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    accounts.pinned_profile_for_test(&session).await
}

#[tokio::test]
async fn two_accounts_run_a_program_each_at_the_same_time() {
    let both = pair();
    let boot = boot(true, &both, Some(owner()), Agent::KeepsSessions).await;
    let [first, second] = &both;
    let one = create_on(&boot, first, second).await;
    let two = create_on(&boot, second, first).await;
    for (target, profile) in [(&one, first), (&two, second), (&one, first)] {
        prompt_and_wait(&boot, target, profile).await;
    }
    for (profile, turns) in [(first, 2), (second, 1)] {
        assert_eq!(starts(&boot, profile).len(), 1);
        assert_eq!(turns_under(&boot, profile).len(), turns);
        assert_eq!(active(&boot, profile), 1);
    }
    boot.stop().await;
}

/// One of two programs dies. The other account's session goes on, and the dead one's opens
/// again on its own account.
#[tokio::test]
async fn the_end_of_one_program_leaves_the_other_accounts_session() {
    let both = pair();
    let boot = boot(true, &both, Some(owner()), Agent::KeepsSessions).await;
    let [first, second] = &both;
    let one = create_on(&boot, first, second).await;
    let two = create_on(&boot, second, first).await;
    super::both_harnesses::kill_program(&boot, first).await;
    assert_eq!((active(&boot, first), active(&boot, second)), (0, 1));
    prompt_and_wait(&boot, &two, second).await;
    after_the_crash_pause(&boot.clock, load(&boot, &one))
        .await
        .unwrap();
    prompt_and_wait(&boot, &one, first).await;
    prompt_and_wait(&boot, &two, second).await;
    assert_eq!(pinned(&boot, &one).await, Some(first.profile_id));
    assert_eq!(starts(&boot, first).len(), 2);
    assert_eq!(starts(&boot, second).len(), 1);
    boot.stop().await;
}

#[tokio::test]
async fn a_closed_session_starts_no_program_and_opens_on_its_own_account() {
    let both = pair();
    let [first, second] = &both;
    let live = boot(true, &both, Some(owner()), Agent::KeepsSessions).await;
    let target = create_on(&live, first, second).await;
    close(&live, &target).await;
    wait_for_account_state("the closed session to leave its account", async || {
        active(&live, first) == 0
    })
    .await;
    refused_everywhere(&live, &target, SessionCommandRefusal::Closed).await;
    let home = live.stop().await;

    let cold = boot_in(home, true, &[], Some(owner()), Agent::KeepsSessions).await;
    let programs = starts(&cold, first).len();
    refused_everywhere(&cold, &target, SessionCommandRefusal::Closed).await;
    assert_eq!(starts(&cold, first).len(), programs);
    // Only an enrolled Mac reopens (`harness_accounts_reopen.rs`). This is the row it leaves.
    save_state(&cold, &target, SessionDesiredState::Open).await;
    load(&cold, &target).await.unwrap();
    assert_eq!((active(&cold, first), active(&cold, second)), (1, 0));
    assert_eq!(starts(&cold, first).len(), programs + 1);
    prompt_and_wait(&cold, &target, first).await;
    cold.stop().await;
}

/// The page saves a new account while the Host runs. Its endpoint is there already.
async fn sign_in_first_account(boot: &Boot, profile: &AccountProfile) {
    let controller = boot.runtime.harness_accounts().unwrap().controller();
    controller.store().save_profile(profile).await.unwrap();
    controller.sign_in_saved(profile).await;
}

#[tokio::test]
async fn the_first_antigravity_account_after_a_start_serves_without_a_restart() {
    let boot = boot(true, &[], Some(owner()), Agent::KeepsSessions).await;
    assert!(boot.available);
    let refused = try_create(&boot).await.unwrap_err();
    assert!(refused.contains("Machines page"), "{refused}");
    let profile = antigravity_profile(3, owner());
    sign_in_first_account(&boot, &profile).await;
    let target = try_create(&boot).await.unwrap();
    prompt_and_wait(&boot, &target, &profile).await;
    boot.stop().await;
}

#[tokio::test]
async fn the_first_claude_account_after_a_start_serves_without_a_restart() {
    use super::claude_startup::{Agent, try_create_target};
    let boot = super::claude_startup::boot(true, &[], Some(owner()), Agent::KeepsSessions).await;
    assert!(boot.available);
    let refused = try_create_target(&boot, human()).await.unwrap_err();
    assert!(refused.contains("Machines page"), "{refused}");
    let profile = claude_profile(3, owner());
    sign_in_first_account(&boot, &profile).await;
    let target = try_create_target(&boot, human()).await.unwrap();
    prompt_and_wait(&boot, &target, &profile).await;
    boot.stop().await;
}

/// The session the agent named last, and the account its row was stored with.
pub(super) async fn stored_session(
    boot: &Boot,
    profile: &AccountProfile,
) -> Option<(Target, Option<String>)> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let database = boot.home.service.path().join("provider-operations.sqlite");
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(database))
        .await
        .unwrap();
    let row: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT target_service_id,target_session_id,account_profile_id FROM provider_session_records",
    )
    .fetch_optional(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    let (service, session, account) = row?;
    let endpoint_id = profile.harness.canonical_endpoint_id().to_owned();
    let target = Target {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: service.try_into().unwrap(),
            endpoint_id: endpoint_id.try_into().unwrap(),
        },
        session_id: session.try_into().unwrap(),
    };
    Some((target, account))
}

/// The Host goes away after a create stored its session and before it settled. The row
/// names the account from its first insert, so the next run loads the session there.
async fn stop_during_a_create(first: Boot, profile: AccountProfile) -> HostHome {
    let accounts = first.runtime.harness_accounts().unwrap();
    accounts.hold_create_until_commands_for_test();
    let endpoint = profile.harness.canonical_endpoint_id();
    let request = create_request_on(&first.client, &first.root, endpoint, human()).await;
    let client = first.client.clone();
    let creating = tokio::spawn(async move {
        crate::provider_conversation_submission::create_provider_conversation(&client, request)
            .await
            .is_ok()
    });
    let mut stored = None;
    wait_for_account_state("the create to store its session", async || {
        stored = stored_session(&first, &profile).await;
        stored.is_some()
    })
    .await;
    let (_, account) = stored.unwrap();
    assert_eq!(
        account,
        Some(String::from(profile.profile_id)),
        "the first insert"
    );
    assert!(!creating.is_finished());
    creating.abort();
    // The stop gives an open operation ten seconds, and this create never ends by itself.
    let clock = first.clock.clone();
    let Boot { runtime, home, .. } = first;
    let mut stopping = Box::pin(runtime.shutdown());
    let stopped = loop {
        let budget = Duration::from_secs(10);
        tokio::select! {
            biased;
            stopped = &mut stopping => break stopped,
            () = clock.not_due_check_now(clock.monotonic_now() + budget) => {
                clock.advance(budget).unwrap();
            }
        }
    };
    let cut_off = stopped.unwrap_err().to_string();
    assert!(cut_off.contains("operation drain timed out"), "{cut_off}");
    home
}

#[tokio::test]
async fn an_antigravity_create_the_host_stopped_in_loads_on_its_account() {
    let profile = antigravity_profile(3, owner());
    let one = std::slice::from_ref(&profile);
    let first = boot(true, one, Some(owner()), Agent::KeepsSessions).await;
    let home = stop_during_a_create(first, profile.clone());
    let home = home.await;
    let next = boot_in(home, true, &[], Some(owner()), Agent::KeepsSessions).await;
    let (target, _) = stored_session(&next, &profile).await.unwrap();
    load(&next, &target).await.unwrap();
    prompt_and_wait(&next, &target, &profile).await;
    next.stop().await;
}

#[tokio::test]
async fn a_claude_create_the_host_stopped_in_loads_on_its_account() {
    use super::claude_startup::{Agent, boot, boot_in};
    let profile = claude_profile(3, owner());
    let one = std::slice::from_ref(&profile);
    let first = boot(true, one, Some(owner()), Agent::KeepsSessions).await;
    let home = stop_during_a_create(first, profile.clone());
    let home = home.await;
    let next = boot_in(home, true, &[], Some(owner()), Agent::KeepsSessions).await;
    let (target, _) = stored_session(&next, &profile).await.unwrap();
    load(&next, &target).await.unwrap();
    prompt_and_wait(&next, &target, &profile).await;
    next.stop().await;
}
