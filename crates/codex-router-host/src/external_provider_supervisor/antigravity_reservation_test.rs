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
    ConversationOperationFailureStage, OperationId, ProviderKind, ProviderOperationEffect,
    ProviderOperationKind,
};
use std::{fs, path::Path, sync::Arc};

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
    binding.runtime.provider = ProviderKind::Antigravity.into();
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
