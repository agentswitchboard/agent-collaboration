//! Observe retirement in the pool before issuing the next public request.
use super::{
    AntigravityAccountId, AsyncSqliteStateStore, OperationId, ReauthResult, Rig, Running,
    RuntimeClock, SessionRef, fs, new_identity, provider_proxy_database_path,
    submit_provider_create, submit_provider_prompt,
};
use collaboration_client::{ClientError, ConversationClientError};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{ConversationOperationFailureKind, EndpointAvailability};
use rustix::process::{Pid, Signal, kill_process};

#[path = "antigravity_cache_warm.rs"]
mod antigravity_cache_warm;

fn child_pids(rig: &Rig, index: usize) -> Vec<Pid> {
    fs::read_to_string(rig.profile(index).join("starts"))
        .unwrap()
        .lines()
        .map(|line| Pid::from_raw(line.parse().unwrap()).unwrap())
        .collect()
}

async fn availability(running: &Running) -> EndpointAvailability {
    running
        .client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|description| description.endpoint == running.endpoint)
        .unwrap()
        .availability
}

async fn create_on(rig: &Rig, running: &Running, index: usize) -> SessionRef {
    let id = OperationId::generate();
    submit_provider_create(&running.client, running.create(id.clone()))
        .await
        .unwrap();
    rig.pinned(&id, index).await
}

async fn kill_and_observe(rig: &Rig, running: &Running, index: usize) {
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    let pool = supervisor
        .antigravity_pool_for_test(&running.endpoint)
        .unwrap();
    let id = rig.accounts[index];
    assert!(!pool.runtime_retired(id));
    let pid = *child_pids(rig, index).last().unwrap();
    kill_process(pid, Signal::KILL).unwrap();
    for _ in 0..256 {
        if pool.runtime_retired(id) {
            return;
        }
        // Each endpoint query yields to the runtime without advancing a wall clock.
        let _current = availability(running).await;
    }
    panic!("the pool never retired profile {index}");
}

async fn reauthenticate(rig: &Rig, index: usize) {
    let registry = AsyncSqliteStateStore::open(&provider_proxy_database_path(rig.path()))
        .await
        .unwrap();
    let account = AntigravityAccountId::try_from(rig.accounts[index]).unwrap();
    let now = rig.clock.utc_now();
    let attempt = new_identity(now).unwrap();
    let lock =
        codex_router_antigravity_pool::profile_lock::lock_file(rig.path(), rig.accounts[index])
            .unwrap();
    lock.try_lock().unwrap();
    registry
        .begin_reauth(account, attempt, false, now)
        .await
        .unwrap();
    registry
        .finish_reauth(account, attempt, ReauthResult::Valid, now)
        .await
        .unwrap();
    registry.close().await.unwrap();
}

async fn expect_endpoint_retired(running: &Running) {
    for _ in 0..256 {
        if let EndpointAvailability::Unavailable { reason, fix, .. } = availability(running).await {
            assert_eq!(String::from(reason), "provider process retired");
            assert_eq!(
                String::from(fix.unwrap()),
                "restart the Host to relaunch the provider"
            );
            return;
        }
    }
    panic!("last profile exited but endpoint retirement was never published");
}

#[tokio::test]
async fn dead_profile_is_excluded_and_its_pin_fails_closed_at_the_same_revision() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let pinned = create_on(&rig, &running, 0).await;
    kill_and_observe(&rig, &running, 0).await;
    assert!(matches!(
        availability(&running).await,
        EndpointAvailability::Available { .. }
    ));
    create_on(&rig, &running, 1).await;
    let rejection = submit_provider_prompt(&running.client, running.prompt(&pinned))
        .await
        .unwrap_err();
    let ConversationClientError::Client(ClientError::Rejected {
        data: Some(data), ..
    }) = rejection
    else {
        panic!("expected typed refusal: {rejection:?}")
    };
    assert_eq!(data["kind"], "unavailable");
    assert_eq!(data["effect"], "none");
    assert_eq!(
        data["message"],
        "Antigravity profile 'first' runtime retired; sign in again or restart the Host"
    );
    assert!(
        !fs::read_to_string(rig.profile(1).join("calls"))
            .unwrap()
            .contains("session/prompt")
    );
    kill_and_observe(&rig, &running, 1).await;
    expect_endpoint_retired(&running).await;
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn replacing_last_live_profile_keeps_endpoint_available_and_watches_new_child() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let pinned = create_on(&rig, &running, 0).await;
    kill_and_observe(&rig, &running, 1).await;
    reauthenticate(&rig, 0).await;
    submit_provider_prompt(&running.client, running.prompt(&pinned))
        .await
        .unwrap();
    assert_eq!(child_pids(&rig, 0).len(), 2);
    create_on(&rig, &running, 0).await;
    assert!(matches!(
        availability(&running).await,
        EndpointAvailability::Available { .. }
    ));
    kill_and_observe(&rig, &running, 0).await;
    expect_endpoint_retired(&running).await;
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn new_auth_revision_revives_a_dead_pinned_profile_while_peer_is_live() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let pinned = create_on(&rig, &running, 0).await;
    kill_and_observe(&rig, &running, 0).await;
    reauthenticate(&rig, 0).await;
    submit_provider_prompt(&running.client, running.prompt(&pinned))
        .await
        .unwrap();
    assert_eq!(child_pids(&rig, 0).len(), 2);
    create_on(&rig, &running, 0).await;
    assert!(matches!(
        availability(&running).await,
        EndpointAvailability::Available { .. }
    ));
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn new_session_revives_reauthenticated_profile_without_a_previous_pin() {
    let rig = Rig::new().await;
    fs::write(rig.profile(0).join("quota"), "0").unwrap();
    let running = rig.start().await;
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    let pool = supervisor
        .antigravity_pool_for_test(&running.endpoint)
        .unwrap();
    let account = rig.accounts[1];
    let (revision, epoch) = pool.passive_live_door(account).unwrap();
    kill_and_observe(&rig, &running, 1).await;
    assert!(!pool.is_endpoint_retired());
    assert!(
        supervisor
            .create(running.create(OperationId::generate()))
            .await
            .is_err()
    );
    assert_eq!(child_pids(&rig, 1).len(), 1);
    reauthenticate(&rig, 1).await;
    let current = pool.dispatch_lease(account).await.unwrap().revision;
    assert!(current > revision);

    create_on(&rig, &running, 1).await;
    let (live_revision, live_epoch) = pool.passive_live_door(account).unwrap();
    assert_eq!(live_revision, current);
    assert!(live_epoch > epoch);
    assert_eq!(child_pids(&rig, 1).len(), 2);
    drop((pool, supervisor));
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn endpoint_retirement_refuses_create_and_pinned_prompt_even_after_reauth() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let pinned = create_on(&rig, &running, 0).await;
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    let pool = supervisor
        .antigravity_pool_for_test(&running.endpoint)
        .unwrap();
    let revision = pool.passive_live_door(rig.accounts[0]).unwrap().0;
    kill_and_observe(&rig, &running, 0).await;
    kill_and_observe(&rig, &running, 1).await;
    expect_endpoint_retired(&running).await;
    reauthenticate(&rig, 0).await;
    assert!(pool.dispatch_lease(rig.accounts[0]).await.unwrap().revision > revision);
    assert!(pool.is_endpoint_retired());

    for refusal in [
        supervisor
            .create(running.create(OperationId::generate()))
            .await
            .unwrap_err(),
        supervisor
            .prompt(running.prompt(&pinned))
            .await
            .unwrap_err(),
    ] {
        assert_eq!(refusal.kind, ConversationOperationFailureKind::Unavailable);
        assert_eq!(
            String::from(refusal.message),
            "Antigravity endpoint retired; restart the Host to relaunch it"
        );
    }
    assert_eq!(child_pids(&rig, 0).len(), 1);
    assert!(pool.is_endpoint_retired());
    drop((pool, supervisor));
    running.host.shutdown().await.unwrap();
}
