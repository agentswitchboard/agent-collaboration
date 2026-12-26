//! A session that was closed or archived, with accounts on: nothing brings it back but an
//! explicit reopen, and until then it costs its account nothing.
#![deny(clippy::wildcard_enum_match_arm)]
use super::claude_session_life::{active, close, load, starts};
use super::claude_startup::*;
use super::older_sessions::{before_accounts, launches, older_turn, read_pin};
use super::*;
use collaboration_protocol::{OperationId, SessionRef as Target};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_store_contracts::{SessionCommandRefusal, SessionDesiredState};

async fn save_state(boot: &Boot, target: &Target, state: SessionDesiredState) {
    let mut store = ProviderOperationStore::open(&database(&boot.home))
        .await
        .unwrap();
    assert!(
        store
            .set_session_desired_state(target, state, 200)
            .await
            .unwrap()
    );
    store.close().await.unwrap();
}

/// Main archives only what Central ended for good. The row is all that these paths read.
async fn archive(boot: &Boot, target: &Target) {
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(database(&boot.home)))
            .await
            .unwrap();
    let changed = sqlx::query(
        "UPDATE provider_session_records SET desired_state='archived', closed_at_ms=NULL
         WHERE target_session_id=?",
    )
    .bind(String::from(target.session_id.clone()))
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    db.close().await.unwrap();
}

fn database(home: &HostHome) -> PathBuf {
    home.service.path().join("provider-operations.sqlite")
}

/// Load and prompt through the client, and the door that deliveries, schedules and compact
/// take without a load operation.
async fn refused_everywhere(boot: &Boot, target: &Target, reason: SessionCommandRefusal) {
    let reason = reason.to_string();
    for (path, answer) in [
        ("load", load(boot, target).await),
        ("prompt", prompt_result(boot, target).await),
    ] {
        let refusal = answer.unwrap_err();
        assert!(refusal.contains(&reason), "{path}: {refusal}");
    }
    let supervisor = boot.runtime.provider_supervisor_for_test().unwrap();
    let refusal = supervisor
        .fence_load(target, &OperationId::generate())
        .await
        .err()
        .unwrap();
    assert_eq!(String::from(refusal.message), reason);
}

#[tokio::test]
async fn a_closed_session_leaves_its_account_and_nothing_brings_it_back_but_a_reopen() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (target, session) = create_claude_session(&boot).await;
    assert_eq!(active(&boot, &profile), 1);
    close(&boot, &target).await;
    wait_for_account_state(
        "the closed session to leave the account's load",
        async || active(&boot, &profile) == 0,
    )
    .await;
    let workers = starts(&boot, &profile).len();

    refused_everywhere(&boot, &target, SessionCommandRefusal::Closed).await;
    archive(&boot, &target).await;
    refused_everywhere(&boot, &target, SessionCommandRefusal::Archived).await;

    assert_eq!(active(&boot, &profile), 0);
    assert_eq!(starts(&boot, &profile).len(), workers);
    assert!(turns_under(&boot, &profile).is_empty());
    // A closed session keeps its account in the row.
    assert_eq!(
        accounts.pinned_profile_for_test(&session).await,
        Some(profile.profile_id)
    );
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_closed_session_starts_no_worker_after_a_restart_and_opens_on_its_own_account() {
    let first = claude_profile(3, owner());
    let mut second = claude_profile(4, owner());
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    let live = boot(
        true,
        std::slice::from_ref(&first),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let (target, session) = create_claude_session(&live).await;
    close(&live, &target).await;
    wait_for_account_state(
        "the closed session to leave the account's load",
        async || active(&live, &first) == 0,
    )
    .await;
    let accounts = live.runtime.harness_accounts().unwrap();
    accounts
        .controller()
        .set_admin_status(first.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let home = live.stop().await;

    // This run boots on the other account, so the first has no worker of its own yet.
    let cold = boot_in(
        home,
        true,
        std::slice::from_ref(&second),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let accounts = cold.runtime.harness_accounts().unwrap();
    accounts
        .controller()
        .set_admin_status(first.profile_id, ProfileAdminStatus::Enabled)
        .await
        .unwrap();
    let workers = starts(&cold, &first).len();
    refused_everywhere(&cold, &target, SessionCommandRefusal::Closed).await;
    assert_eq!(starts(&cold, &first).len(), workers);
    assert_eq!((active(&cold, &first), active(&cold, &second)), (0, 0));

    // Only an enrolled Mac reopens (`harness_accounts_reopen.rs`). This is the row it leaves.
    save_state(&cold, &target, SessionDesiredState::Open).await;
    load(&cold, &target).await.unwrap();
    assert_eq!((active(&cold, &first), active(&cold, &second)), (1, 0));
    assert_eq!(starts(&cold, &first).len(), workers + 1);
    assert_eq!(
        accounts.pinned_profile_for_test(&session).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&cold, &target, &first).await;
    cold.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_closed_older_session_starts_no_program_and_opens_in_its_old_home() {
    let (home, target) = before_accounts().await;
    let profile = claude_profile(3, owner());
    let on = boot_in(
        home,
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::History,
    )
    .await;
    let before = launches(&on.root).len();
    save_state(
        &on,
        &target,
        SessionDesiredState::Closed { closed_at_ms: 150 },
    )
    .await;
    refused_everywhere(&on, &target, SessionCommandRefusal::Closed).await;
    assert_eq!(launches(&on.root).len(), before);
    assert_eq!(active(&on, &profile), 0);

    save_state(&on, &target, SessionDesiredState::Open).await;
    load(&on, &target).await.unwrap();
    older_turn(&on, &target, 2).await;
    let started = launches(&on.root);
    assert_eq!(started.len(), before + 1);
    assert_eq!(started.last().unwrap()["proxy"], true);

    // Closed while it runs: it loses its place, and the program stays for its siblings.
    close(&on, &target).await;
    let supervisor = on.runtime.provider_supervisor_for_test().unwrap();
    wait_for_account_state("the older session to leave its worker", async || {
        supervisor.live_binding(&target).is_none()
    })
    .await;
    drop(supervisor);
    refused_everywhere(&on, &target, SessionCommandRefusal::Closed).await;
    assert_eq!(launches(&on.root).len(), before + 1);
    assert_eq!(active(&on, &profile), 0);
    assert_eq!(read_pin(&on.home, &target).await, None);
    on.stop().await;
}
