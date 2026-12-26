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
