use super::{SupervisorRig, pause, prepare_root, wait, write_profile};
use crate::external_provider_supervisor::provider_admission_policy::AdmissionMode;
use codex_router_antigravity_pool::ModelFamily;
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationOperationFailureStage, ConversationOperationReconcileRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput, OperationId, ProviderKind,
    ProviderOperationEffect, ProviderOperationKind,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{fs, path::Path, sync::Arc};
use tokio::{io::AsyncReadExt, net::UnixListener};

async fn two_accounts(root: &Path) -> SupervisorRig {
    let registry = AsyncSqliteStateStore::open(&provider_proxy_database_path(root))
        .await
        .unwrap();
    let now = "2026-12-12T00:00:00Z".parse().unwrap();
    for (name, prefix, quota) in [("first", "1", "0.9"), ("second", "2", "0.8")] {
        let home = root.join(name);
        write_profile(&home, name, prefix, quota);
        registry
            .register_antigravity_account(
                AntigravityAccountId::new(now).unwrap(),
                &AntigravityAccountLabel::parse(name).unwrap(),
                &AntigravityProfileHome::parse(&home).unwrap(),
                &EnrolledPrincipal::from_status(name).unwrap(),
                now,
            )
            .await
            .unwrap();
    }
    registry.close().await.unwrap();
    let mut binding = crate::external_provider_supervisor::tests::binding();
    binding.endpoint.endpoint_id = "antigravity-local".to_owned().try_into().unwrap();
    binding.runtime.provider = ProviderKind::Antigravity;
    SupervisorRig::open(root, binding).await
}

fn creates(root: &Path) -> usize {
    ["first", "second"]
        .into_iter()
        .map(|name| {
            fs::read_to_string(root.join(name).join("calls"))
                .unwrap()
                .lines()
                .filter(|l| *l == "session/new")
                .count()
        })
        .sum()
}

#[tokio::test]
async fn cancelled_admission_releases_held_account_before_sql() {
    let root = prepare_root();
    let rig = two_accounts(root.path()).await;
    let host = &rig.supervisor;
    let id = OperationId::generate();
    let (hold, reached, resume) = pause();
    *host
        .controller
        .test_state()
        .admission_test_pause
        .lock()
        .unwrap() = Some(hold);
    let guard = rig
        .pool
        .select_and_reserve(ModelFamily::Gemini)
        .await
        .unwrap();
    let mut pending = Box::pin(host.admit_scoped_for_test(
        host.admission_deadline_for_test(),
        id.clone(),
        ProviderOperationKind::ConversationCreate,
        rig.binding.clone(),
        None,
        AdmissionMode::HANDOFF,
        Some(Arc::new(
            crate::session_authority_adapters::PoolReservation(guard),
        )),
    ));
    tokio::select! {
        result=reached=>result.unwrap(),
        _=&mut pending=>panic!("admission finished before cancellation"),
    }
    assert_eq!(rig.pool.active_reservations(), 1);
    drop(pending);
    resume.send(()).unwrap();
    host.wait_for_reservation_for_test(&id).await;
    assert!(
        host.services
            .store
            .lock()
            .await
            .inspect(&id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(rig.pool.active_reservations(), 0);
    assert_eq!(creates(root.path()), 0);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_persistence_error_releases_selected_account() {
    let root = prepare_root();
    let rig = two_accounts(root.path()).await;
    let host = &rig.supervisor;
    let id = OperationId::generate();
    host.services
        .fixture_store
        .lock()
        .await
        .fail_next_dispatch_mark_of(&id);
    host.create(rig.request(id.clone(), root.path()))
        .await
        .unwrap();
    let failure = host.wait(wait(id)).await.unwrap_err();
    assert_eq!(failure.stage, ConversationOperationFailureStage::Dispatch);
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(
        String::from(failure.message),
        "the store couldn't record the dispatch mark, so nothing was sent"
    );
    assert_eq!(rig.pool.active_reservations(), 0);
    assert_eq!(creates(root.path()), 0);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn same_id_loser_returns_only_its_reservation() {
    let root = prepare_root();
    let rig = two_accounts(root.path()).await;
    let host = &rig.supervisor;
    let id = OperationId::generate();
    let (hold, reached, resume) = pause();
    *host
        .controller
        .test_state()
        .admission_before_reservation_test_pause
        .lock()
        .unwrap() = Some(hold);
    let mut loser = Box::pin(host.create(rig.request(id.clone(), root.path())));
    tokio::select! {
        result=reached=>result.unwrap(),
        _=&mut loser=>panic!("loser never reserved"),
    }
    assert_eq!(rig.pool.active_reservations(), 1);
    let (dispatch, marked, finish) = pause();
    *host
        .controller
        .test_state()
        .dispatch_mark_test_pause
        .lock()
        .unwrap() = Some(dispatch);
    let winner = host
        .create(rig.request(id.clone(), root.path()))
        .await
        .unwrap();
    marked.await.unwrap();
    assert_eq!(rig.pool.active_reservations(), 2);
    resume.send(()).unwrap();
    assert_eq!(
        loser.await.unwrap().operation.operation_id,
        winner.operation.operation_id
    );
    assert_eq!(rig.pool.active_reservations(), 1);
    finish.send(()).unwrap();
    host.wait(wait(id)).await.unwrap();
    assert_eq!(rig.pool.active_reservations(), 0);
    assert_eq!(creates(root.path()), 1);
    host.shutdown().await.unwrap();
}

async fn create_to_the_end(rig: &SupervisorRig, root: &Path) -> collaboration_protocol::SessionRef {
    let id = OperationId::generate();
    rig.supervisor
        .create(rig.request(id.clone(), root))
        .await
        .unwrap();
    let output = rig.supervisor.wait(wait(id)).await.unwrap().output;
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = output
    else {
        panic!("the other account's create must succeed: {output:?}")
    };
    target
}

/// One create waits, then ends with an unknown outcome. The other account's creates
/// and prompts go on, also when the last write failed and the row cannot be read.
async fn one_create_does_not_hold_up_the_others(row_is_readable: bool) {
    let root = prepare_root();
    let path = root.path();
    let rig = two_accounts(path).await;
    let host = &rig.supervisor;
    let sockets = ["first", "second"]
        .map(|name| UnixListener::bind(path.join(name).join("before.sock")).unwrap());
    let id = OperationId::generate();
    host.create(rig.request(id.clone(), path)).await.unwrap();
    let (name, mut socket) = tokio::select! {
        held = sockets[0].accept() => ("first", held.unwrap().0),
        held = sockets[1].accept() => ("second", held.unwrap().0),
    };
    let other_name = if name == "first" { "second" } else { "first" };
    assert_eq!(socket.read_u8().await.unwrap(), b'R');
    for account in ["first", "second"] {
        fs::remove_file(path.join(account).join("before.sock")).unwrap();
    }
    assert_eq!(rig.pool.active_reservations(), 1);

    let other = create_to_the_end(&rig, path).await;
    assert_eq!(rig.prompt_to_the_end(other.clone()).await, other_name);

    let mut database = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path.join("provider.sqlite"))
            .busy_timeout(std::time::Duration::from_secs(5)),
    )
    .await
    .unwrap();
    let binding: String =
        sqlx::query_scalar("SELECT binding_json FROM provider_operations WHERE operation_id=?")
            .bind(id.as_str())
            .fetch_one(&mut database)
            .await
            .unwrap();
    let mut store_binding = async |value: &str| {
        sqlx::query("UPDATE provider_operations SET binding_json=? WHERE operation_id=?")
            .bind(value)
            .bind(id.as_str())
            .execute(&mut database)
            .await
            .unwrap();
    };
    if !row_is_readable {
        store_binding("{}").await;
    }
    let pid = fs::read_to_string(path.join(name).join("starts")).unwrap();
    let killed = std::process::Command::new("/bin/kill")
        .args(["-KILL", pid.lines().last().unwrap()])
        .status()
        .unwrap();
    assert!(killed.success());
    let _uncertain = host.wait(wait(id.clone())).await;
    assert_eq!(rig.prompt_to_the_end(other.clone()).await, other_name);
    create_to_the_end(&rig, path).await;

    store_binding(&binding).await;
    for _ in 0..2 {
        host.reconcile(ConversationOperationReconcileRequest {
            operation_id: id.clone(),
        })
        .await
        .unwrap();
        create_to_the_end(&rig, path).await;
        assert_eq!(rig.prompt_to_the_end(other.clone()).await, other_name);
    }
    host.shutdown().await.unwrap();

    let next = SupervisorRig::open(path, rig.binding.clone()).await;
    create_to_the_end(&next, path).await;
    next.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_waiting_or_uncertain_antigravity_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(true).await;
}

#[tokio::test]
async fn an_unreadable_uncertain_antigravity_create_concerns_its_own_account_only() {
    one_create_does_not_hold_up_the_others(false).await;
}
