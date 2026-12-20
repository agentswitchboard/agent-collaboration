//! Observe retirement in the pool before issuing the next public request.
use super::{
    AntigravityAccountId, AsyncSqliteStateStore, OperationId, ReauthResult, Rig, Running,
    RuntimeClock, SessionRef, fs, new_identity, provider_proxy_database_path,
    submit_provider_create, submit_provider_prompt,
};
use collaboration_client::{ClientError, ConversationClientError};
use collaboration_protocol::EndpointAvailability;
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
async fn dead_profile_is_excluded_and_its_pin_fails_closed_until_host_restart() {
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
        "Antigravity profile 'first' runtime retired; restart the Host to relaunch it"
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
