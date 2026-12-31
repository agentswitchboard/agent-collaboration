//! Register through the Host without launching a harness. Nothing can publish a startup event.
use super::super::{read_client::ticket_credential, stack::V10Stack};
use super::{SESSION_WORKSPACE, register_managed_parent};
use collaboration_protocol::{ProviderIdentity, SessionRef};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_calls::{
    CommandAction, CommandRequest, InspectRequest, ReadContractVersion,
};
use switchboard_session_events::{SESSION_LOG_FILE_NAME, session_log_key};

async fn log(stack: &V10Stack) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(stack.collaboration_directory().join(SESSION_LOG_FILE_NAME)),
    )
    .await
    .expect("open existing log")
}

async fn register(stack: &V10Stack) -> SessionRef {
    register_managed_parent(
        stack.runtime(),
        &stack.session.endpoint,
        stack.work_directory(),
    )
    .await
}

async fn workspace_rows(db: &mut SqliteConnection, target: &SessionRef) -> Vec<Option<String>> {
    sqlx::query_scalar("SELECT CASE WHEN length(CAST(workspace_id AS BLOB)) = 36 THEN workspace_id END FROM session_headers WHERE agent_session_id = ?1 LIMIT 2")
        .bind(String::from(target.session_id.clone()))
        .fetch_all(db).await.expect("daemon workspace lookup")
}

async fn empty_history(stack: &V10Stack, db: &mut SqliteConnection, target: &SessionRef) -> String {
    let central = stack
        .runtime()
        .registration_for_test()
        .expect("registrar")
        .registered_central_session_id(target)
        .await
        .expect("registration")
        .expect("Central ID");
    assert_eq!(
        workspace_rows(db, target).await,
        [Some(SESSION_WORKSPACE.to_owned())],
        "registered Claude session must resolve before its first event"
    );
    let key = session_log_key(&ProviderIdentity::session_to_board(target).expect("board address"));
    let (history, newest): (String, i64) = sqlx::query_as(
        "SELECT s.history_id, s.newest_event_number FROM session_headers h \
         JOIN session_histories s ON s.history_id = h.current_history_id AND s.session_log_id = h.session_log_id \
         WHERE h.session_key = ? AND h.agent_kind = 'claude-local' AND h.agent_session_id = ? AND h.central_session_id = ?")
        .bind(key.as_str()).bind(String::from(target.session_id.clone())).bind(central.as_str())
        .fetch_one(db).await.expect("exact registration");
    assert_eq!(newest, 0);
    history
}

#[tokio::test]
async fn empty_registration_admits_reads_and_first_command_on_the_same_history() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let mut db = log(&stack).await;
    let target = register(&stack).await;
    let history = empty_history(&stack, &mut db, &target).await;
    let address = stack.address_of(&String::from(target.session_id));
    let inspect = serde_json::to_value(InspectRequest {
        side_lease_id: None,
        address: address.clone(),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("inspect");
    let answer = stack
        .reader
        .call("session_read_inspect", &inspect, Some(&ticket))
        .await
        .expect("read")
        .structured();
    assert_eq!(
        answer["body"]["readiness"]["historyId"], history,
        "{answer}"
    );
    let rename = serde_json::to_value(CommandRequest {
        side_lease_id: None,
        address,
        read_version: ReadContractVersion::SERVED,
        request_id: "019f0000-0000-7000-8000-00000000c0df"
            .parse()
            .expect("request"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: u64::MAX,
        action: CommandAction::RenameSession {
            title: "First change".to_owned(),
        },
    })
    .expect("rename");
    let result = stack
        .reader
        .call("session_command_submit", &rename, Some(&ticket))
        .await
        .expect("command")
        .structured();
    assert_eq!(result["ending"]["kind"], "renamed", "{result}");
    let newest: i64 = sqlx::query_scalar(
        "SELECT s.newest_event_number FROM session_histories s \
        JOIN session_headers h ON h.current_history_id = s.history_id WHERE s.history_id = ?",
    )
    .bind(history)
    .fetch_one(&mut db)
    .await
    .expect("same current history");
    assert!(newest > 0);
    stack.stop().await;
}

// Leave both real registration stores filled as in 0.1.283, with no log row.
// Refusing just this insert also proves log failure cannot undo Central registration.
async fn register_without_log(stack: &V10Stack, db: &mut SqliteConnection) -> SessionRef {
    sqlx::query(
        "CREATE TRIGGER unavailable_header BEFORE INSERT ON session_headers \
        BEGIN SELECT RAISE(ABORT, 'log unavailable'); END",
    )
    .execute(&mut *db)
    .await
    .expect("block log inserts");
    let target = register(stack).await;
    sqlx::query("DROP TRIGGER unavailable_header")
        .execute(&mut *db)
        .await
        .expect("restore log");
    assert!(workspace_rows(db, &target).await.is_empty());
    target
}

#[tokio::test]
async fn empty_registration_backfilled_on_load() {
    let mut stack = V10Stack::start().await;
    let mut db = log(&stack).await;
    let target = register_without_log(&stack, &mut db).await;
    stack
        .runtime()
        .registration_for_test()
        .expect("registrar")
        .require_open_session(&target)
        .await
        .expect("load");
    empty_history(&stack, &mut db, &target).await;
    stack.stop().await;
}

#[tokio::test]
async fn empty_registration_backfilled_at_startup_leaves_bound_session_untouched() {
    let mut stack = V10Stack::start().await;
    let mut db = log(&stack).await;
    let target = register_without_log(&stack, &mut db).await;
    sqlx::query("UPDATE session_headers SET updated_at = 17")
        .execute(&mut db)
        .await
        .expect("mark seeded row");
    stack.restart().await;
    empty_history(&stack, &mut db, &target).await;
    let preserved: i64 =
        sqlx::query_scalar("SELECT count(*) FROM session_headers WHERE updated_at = 17")
            .fetch_one(&mut db)
            .await
            .expect("bound header");
    assert_eq!(preserved, 1);
    stack.stop().await;
}
