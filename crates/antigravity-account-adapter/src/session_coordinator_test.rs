use super::*;
use crate::{
    AntigravityHomeManager,
    adapter::tests::ScriptedCli,
    test_fixtures::{api_key_profile, manual_clock, oauth_profile, person, private_root},
};
use switchboard_account_contracts::{AuthProbeResult, HarnessAccountAdapter};
use switchboard_credential_custody::{CustodyStoreId, MemorySecretCustodyBackend};

fn coordinator() -> (
    tempfile::TempDir,
    Arc<router_clock::ManualClock>,
    AntigravitySessionCoordinator<ScriptedCli>,
) {
    let (dir, root, default_home) = private_root();
    let clock = manual_clock();
    let adapter = AntigravityAccountAdapter::new(
        AntigravityHomeManager::for_router_root(&root, default_home).unwrap(),
        ScriptedCli {
            signed_in_as: Some("test-user"),
        },
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        clock.clone(),
    );
    let coordinator =
        AntigravitySessionCoordinator::new(adapter, clock.clone(), Duration::from_secs(1));
    (dir, clock, coordinator)
}

/// Hand the generated histories the actual boot epoch, before the Host confirms it.
pub(crate) async fn prepare_boot_history(
    seed: u8,
) -> (
    AntigravityDoorLifecycleOwner,
    Arc<router_clock::ManualClock>,
    crate::AntigravityProfileHome,
    AntigravityLaunchSpec,
) {
    let (_dir, clock, coordinator) = coordinator();
    let profile = oauth_profile(seed, 1);
    let home = coordinator.adapter().homes().home_paths(&profile).unwrap();
    let spec = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    let lifecycle = Arc::into_inner(coordinator.lifecycle).unwrap();
    (lifecycle.into_inner().unwrap(), clock, home, spec)
}

fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: String::from(crate::test_fixtures::id(9)).parse().unwrap(),
        session_id: name.parse().unwrap(),
    }
}

/// A session on a worker, placed as the managed pool does it.
fn place(
    coordinator: &AntigravitySessionCoordinator<ScriptedCli>,
    session: &SessionRef,
    spec: &AntigravityLaunchSpec,
) {
    let fences = coordinator.fences();
    fences
        .begin_load(session, spec.profile_id, spec.epoch)
        .unwrap();
    fences
        .confirm_load(session, spec.profile_id, spec.epoch)
        .unwrap();
}

/// Only its owner's request gets a worker, and only the confirmed worker's epoch serves.
#[tokio::test]
async fn a_worker_serves_a_session_only_after_it_confirms() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let id = profile.profile_id;
    let mut codex = profile.clone();
    codex.harness = AccountHarnessKind::Codex;
    for (profile, requester, refusal) in [
        (&profile, person(2), "another person"),
        (&codex, person(1), "another harness"),
    ] {
        let refused = coordinator.prepare_worker_launch(profile, &requester).await;
        assert!(refused.is_err(), "{refusal}");
        assert_eq!(coordinator.door_state(id).unwrap(), None, "{refusal}");
    }
    let spec = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    assert_eq!(spec.mode, LaunchMode::Create);
    assert!(matches!(
        coordinator.door_state(id).unwrap(),
        Some(RuntimeState::Starting { .. })
    ));
    let one = session("one");
    let fences = coordinator.fences();
    assert!(fences.begin_load(&one, id, spec.epoch).is_err());
    coordinator.confirm_worker_ready(&spec).unwrap();
    assert!(matches!(
        coordinator.door_state(id).unwrap(),
        Some(RuntimeState::Ready { .. })
    ));
    // The worker holds no session yet.
    assert!(
        coordinator
            .validate_prompt_dispatch(&one, id, spec.epoch)
            .is_err()
    );
    assert!(coordinator.validate_warm_dispatch(&one, id).is_err());
    place(&coordinator, &one, &spec);
    coordinator
        .validate_prompt_dispatch(&one, id, spec.epoch)
        .unwrap();
    coordinator.validate_warm_dispatch(&one, id).unwrap();
}

/// A missing sealed key must not leave a half-started door.
#[tokio::test]
async fn an_unbuildable_specification_releases_the_door_it_started() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = api_key_profile(2);
    assert!(matches!(
        coordinator
            .prepare_worker_launch(&profile, &person(1))
            .await,
        Err(Error::MissingApiKey)
    ));
    assert!(matches!(
        coordinator.door_state(profile.profile_id).unwrap(),
        Some(RuntimeState::Unhealthy { .. })
    ));
}

#[tokio::test]
async fn failed_start_cannot_be_confirmed_or_retried_before_backoff() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let spec = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator
        .fail_door_start(spec.profile_id, spec.epoch)
        .unwrap();
    assert!(coordinator.confirm_worker_ready(&spec).is_err());
    let cooling = coordinator.door_availability(profile.profile_id).unwrap();
    assert!(!cooling.serves_new_sessions);
    assert!(cooling.cooldown_until_ms.is_some());
    assert!(
        coordinator
            .prepare_worker_launch(&profile, &person(1))
            .await
            .is_err()
    );
    clock.advance(Duration::from_secs(1)).unwrap();
    assert!(
        coordinator
            .door_availability(profile.profile_id)
            .unwrap()
            .serves_new_sessions
    );
    let next = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    assert!(next.epoch > spec.epoch);
    assert!(
        coordinator
            .fail_door_start(spec.profile_id, spec.epoch)
            .is_err()
    );
    coordinator.confirm_worker_ready(&next).unwrap();
}

#[tokio::test]
async fn live_cache_survives_probes_and_joins_until_the_next_epoch() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let adapter = coordinator.adapter();
    let mcp = adapter
        .prepare_door(&profile)
        .await
        .unwrap()
        .app_data_dir
        .join("mcp");
    let cache = mcp.join("router-session_deadbeef");
    let marker = cache.join("tools.json");
    let other = mcp.join("user-server_deadbeef");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir(&other).unwrap();
    let start = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    assert!(!cache.exists(), "boot must remove the stale cache");
    assert!(other.is_dir());
    std::fs::create_dir(&cache).unwrap();
    std::fs::write(&marker, b"live").unwrap();
    let assert_live = || assert_eq!(std::fs::read(&marker).unwrap(), b"live");
    coordinator.confirm_worker_ready(&start).unwrap();
    let one = session("one");
    place(&coordinator, &one, &start);
    assert_live();
    assert!(matches!(
        adapter.probe_auth_status(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { .. }
    ));
    assert_live();
    adapter.probe_quota(&profile).await.unwrap();
    assert_live();
    place(&coordinator, &session("two"), &start);
    assert_live();
    coordinator
        .on_door_crashed(profile.profile_id, start.epoch)
        .unwrap();
    assert!(
        coordinator
            .prepare_worker_launch(&profile, &person(1))
            .await
            .is_err()
    );
    assert_live();
    clock.advance(Duration::from_secs(1)).unwrap();
    let next = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    assert!(next.epoch > start.epoch);
    assert!(
        !cache.exists(),
        "restart must remove the prior epoch's cache"
    );
    assert!(other.is_dir());
}

#[tokio::test]
async fn a_prune_failure_never_blocks_a_new_epoch_or_follows_a_cache_link() {
    let (dir, _, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let adapter = coordinator.adapter();
    let home = adapter.prepare_door(&profile).await.unwrap();
    let outside = dir.path().join("router-session_deadbeef");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(dir.path(), home.app_data_dir.join("mcp")).unwrap();
    assert!(
        adapter
            .homes()
            .prune_stale_router_mcp_cache_dirs(&profile)
            .is_err()
    );
    let spec = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator.confirm_worker_ready(&spec).unwrap();
    assert!(outside.is_dir());
}
