//! One create waits for an agent or ends with an unknown outcome. That concerns its
//! own account only: creates and prompts on the owner's other accounts go on.
use super::both_harnesses::*;
use super::claude_session_life::{set_status, starts};
use super::claude_startup::{Boot, HostHome, account_folder, prompt_and_wait};
use super::*;
use collaboration_protocol::{ConversationOperationReconcileRequest, OperationId};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

async fn database(boot: &Boot) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(boot.home.service.path().join("provider-operations.sqlite"))
            .busy_timeout(Duration::from_secs(5)),
    )
    .await
    .unwrap()
}

/// Replace the stored binding of `operation` and return the one it had.
async fn replace_binding(boot: &Boot, operation: &OperationId, binding: &str) -> String {
    let mut db = database(boot).await;
    let held =
        sqlx::query_scalar("SELECT binding_json FROM provider_operations WHERE operation_id=?")
            .bind(operation.as_str())
            .fetch_one(&mut db)
            .await
            .unwrap();
    sqlx::query("UPDATE provider_operations SET binding_json=? WHERE operation_id=?")
        .bind(binding)
        .bind(operation.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    held
}

async fn one_create_does_not_hold_up_the_others(
    harness: AccountHarnessKind,
    row_is_readable: bool,
) {
    let [first, second] = two_accounts(harness);
    let boot = boot_on(harness, HostHome::new(), &[first.clone(), second.clone()]).await;
    let folder = account_folder(&boot, &first);
    std::fs::write(folder.join("hold-create"), []).unwrap();
    set_status(&boot, &second, ProfileAdminStatus::Disabled).await;
    let request = request_on(&boot, harness).await;
    let operation_id = request.operation_id.clone();
    let mut held = Box::pin(
        crate::provider_conversation_submission::create_provider_conversation(
            &boot.client,
            request,
        ),
    );
    tokio::select! {
        early = &mut held => panic!("the held create returned: {early:?}"),
        () = wait_for_account_state("the first account's agent to hold the create", async || {
            folder.join("create-held").is_file()
        }) => {}
    }
    set_status(&boot, &second, ProfileAdminStatus::Enabled).await;

    // While it waits.
    let other = create_on_account(&boot, &second, &first).await;
    prompt_and_wait(&boot, &other, &second).await;

    // After it ended without anyone knowing whether the agent made a session.
    let binding = if row_is_readable {
        None
    } else {
        Some(replace_binding(&boot, &operation_id, "{}").await)
    };
    let pid = starts(&boot, &first).pop().unwrap();
    let killed = std::process::Command::new("/bin/kill")
        .args(["-KILL", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    assert!(held.await.is_err());
    prompt_and_wait(&boot, &other, &second).await;
    create_on_account(&boot, &second, &first).await;

    if let Some(binding) = binding {
        replace_binding(&boot, &operation_id, &binding).await;
    }
    for _ in 0..2 {
        boot.client
            .reconcile_provider_conversation_operation(ConversationOperationReconcileRequest {
                operation_id: operation_id.clone(),
            })
            .await
            .unwrap();
        create_on_account(&boot, &second, &first).await;
        prompt_and_wait(&boot, &other, &second).await;
    }
    // Its own account is released as well, on a fresh worker.
    std::fs::remove_file(folder.join("hold-create")).unwrap();
    boot.clock.advance(Duration::from_secs(1)).unwrap();
    create_on_account(&boot, &first, &second).await;

    let home = boot.stop().await;
    let next = boot_on(harness, home, &[]).await;
    create_on_account(&next, &second, &first).await;
    create_on_account(&next, &first, &second).await;
    next.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_waiting_or_uncertain_claude_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(AccountHarnessKind::Claude, true).await;
}
#[tokio::test]
async fn a_waiting_or_uncertain_antigravity_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(AccountHarnessKind::Antigravity, true).await;
}

/// The last write of the uncertain create fails too, and its row cannot be read.
#[tokio::test]
async fn an_unreadable_uncertain_claude_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(AccountHarnessKind::Claude, false).await;
}
#[tokio::test]
async fn an_unreadable_uncertain_antigravity_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(AccountHarnessKind::Antigravity, false).await;
}

async fn concurrent_antigravity_creates<const N: usize>(account_count: usize) {
    let harness = AccountHarnessKind::Antigravity;
    let profiles = two_accounts(harness);
    let boot = boot_on(harness, HostHome::new(), &profiles).await;
    let enabled = if account_count == 1 {
        set_status(&boot, &profiles[0], ProfileAdminStatus::Disabled).await;
        std::slice::from_ref(&profiles[1])
    } else {
        profiles.as_slice()
    };
    let accounts = boot.runtime.harness_accounts().unwrap();
    let cold = account_folder(&boot, &profiles[1]);
    assert!(starts(&boot, &profiles[1]).is_empty());
    std::fs::write(cold.join("hold-start"), []).unwrap();
    let mut creates = Box::pin(futures_util::future::try_join_all(
        (0..N).map(|_| try_create_on(&boot, harness)),
    ));
    tokio::select! {
        early = &mut creates => panic!("create batch ended before cold worker release: {early:?}"),
        () = wait_for_account_state("all creates reserved or active during the cold start", async || {
            cold.join("start-held").is_file() && enabled.iter().map(|p| {
                let load = accounts.controller().load_snapshot_for(p.profile_id).unwrap();
                load.active_sessions + load.in_flight_reservations
            }).sum::<u32>() == u32::try_from(N).unwrap()
        }) => {}
    }
    assert_eq!(starts(&boot, &profiles[1]).len(), 1);
    std::fs::remove_file(cold.join("hold-start")).unwrap();
    let targets = creates.await.unwrap();
    assert_eq!(targets.len(), N);
    let mut pins = std::collections::BTreeMap::new();
    for target in targets {
        let session = SessionRef {
            machine_id: accounts.enrolled_machine_for_test().clone(),
            session_id: String::from(target.session_id).parse().unwrap(),
        };
        let id = accounts.pinned_profile_for_test(&session).await.unwrap();
        assert!(enabled.iter().any(|p| p.profile_id == id));
        assert!(pins.insert(session, id).is_none());
    }
    for profile in enabled {
        let id = profile.profile_id;
        assert_eq!(starts(&boot, profile).len(), 1);
        let load = accounts.controller().load_snapshot_for(id).unwrap();
        assert_eq!(load.in_flight_reservations, 0);
        assert_eq!(
            usize::try_from(load.active_sessions).unwrap(),
            pins.values().filter(|p| **p == id).count()
        );
        assert!(load.active_sessions > 0);
    }
    let home = boot.stop().await;
    let restarted = boot_on(harness, home, &[]).await;
    for (session, id) in pins {
        assert_eq!(
            restarted
                .runtime
                .harness_accounts()
                .unwrap()
                .pinned_profile_for_test(&session)
                .await,
            Some(id)
        );
    }
    restarted.stop().await;
}

#[tokio::test]
async fn four_concurrent_antigravity_creates_share_two_workers() {
    concurrent_antigravity_creates::<4>(2).await;
}

#[tokio::test]
async fn three_concurrent_antigravity_creates_join_one_cold_start() {
    concurrent_antigravity_creates::<3>(1).await;
}
