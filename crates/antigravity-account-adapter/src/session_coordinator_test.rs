use super::*;
use crate::{
    AntigravityHomeManager,
    adapter::tests::ScriptedCli,
    test_fixtures::{api_key_profile, manual_clock, oauth_profile, person, private_root},
};
use switchboard_account_contracts::{EpochBoundAppServerLiveness, HarnessAccountAdapter};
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
        .prepare_startup_door(&[profile], &person(1))
        .await
        .unwrap();
    (
        coordinator.lifecycle.into_inner().unwrap(),
        clock,
        home,
        spec,
    )
}

fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: String::from(crate::test_fixtures::id(9)).parse().unwrap(),
        session_id: name.parse().unwrap(),
    }
}

#[tokio::test]
async fn a_prepared_launch_dispatches_only_after_its_worker_confirms() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let one = session("one");
    let spec = coordinator
        .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
        .await
        .unwrap();
    assert!(matches!(
        coordinator.door_state(profile.profile_id).unwrap(),
        Some(RuntimeState::Starting { .. })
    ));
    assert!(
        coordinator
            .validate_prompt_dispatch(&one, profile.profile_id, spec.epoch)
            .is_err()
    );
    assert!(
        coordinator
            .validate_warm_dispatch(&one, profile.profile_id)
            .is_err()
    );
    let handle = coordinator.confirm_launch(&one, &spec).unwrap();
    assert!(handle.is_alive());
    coordinator
        .validate_prompt_dispatch(&one, profile.profile_id, spec.epoch)
        .unwrap();
    coordinator
        .validate_warm_dispatch(&one, profile.profile_id)
        .unwrap();
}

#[tokio::test]
async fn a_failed_worker_start_fences_the_session_and_backs_off_the_door() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let one = session("one");
    let spec = coordinator
        .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
        .await
        .unwrap();
    coordinator.fail_launch(&one, &spec).unwrap();
    assert!(coordinator.confirm_launch(&one, &spec).is_err());
    assert!(
        coordinator
            .validate_prompt_dispatch(&one, profile.profile_id, spec.epoch)
            .is_err()
    );
    let cooling = coordinator.door_availability(profile.profile_id).unwrap();
    assert!(!cooling.serves_new_sessions);
    assert!(cooling.cooldown_until_ms.is_some());
    let restore = LaunchMode::RestorePinned {
        session: one.clone(),
    };
    assert!(
        coordinator
            .prepare_launch(&profile, &person(1), &one, restore.clone())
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
        .prepare_launch(&profile, &person(1), &one, restore)
        .await
        .unwrap();
    assert!(next.epoch > spec.epoch);
    coordinator.confirm_launch(&one, &next).unwrap();
    coordinator
        .validate_prompt_dispatch(&one, profile.profile_id, next.epoch)
        .unwrap();
}

/// A missing sealed key must not leave a half-started door or waiting session.
#[tokio::test]
async fn an_unbuildable_specification_releases_the_door_it_started() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = api_key_profile(2);
    let one = session("one");
    assert!(matches!(
        coordinator
            .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
            .await,
        Err(Error::MissingApiKey)
    ));
    assert!(matches!(
        coordinator.door_state(profile.profile_id).unwrap(),
        Some(RuntimeState::Unhealthy { .. })
    ));
    let create_again = coordinator
        .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
        .await;
    assert!(matches!(
        create_again,
        Err(Error::PinnedSessionFenced { .. })
    ));
}

#[tokio::test]
async fn the_boot_door_runs_the_owners_profile_and_readies_only_on_confirmation() {
    let (_dir, _clock, coordinator) = coordinator();
    let mut disabled = oauth_profile(1, 1);
    disabled.admin_status = switchboard_account_contracts::ProfileAdminStatus::Disabled;
    let someone_else = oauth_profile(2, 2);
    let mut later = oauth_profile(3, 1);
    later.created_at_ms = 5;
    let owned = oauth_profile(4, 1);
    let profiles = [
        disabled,
        someone_else,
        later,
        owned.clone(),
        api_key_profile(5),
    ];
    let spec = coordinator
        .prepare_startup_door(&profiles, &person(1))
        .await
        .unwrap();
    assert_eq!(
        spec.profile_id, owned.profile_id,
        "earliest enabled profile for the owner"
    );
    assert_eq!(spec.mode, LaunchMode::Create);
    assert!(matches!(
        coordinator.door_state(owned.profile_id).unwrap(),
        Some(RuntimeState::Starting { .. })
    ));
    for skipped in [&profiles[0], &profiles[1], &profiles[2], &profiles[4]] {
        assert_eq!(coordinator.door_state(skipped.profile_id).unwrap(), None);
    }
    coordinator.confirm_startup_door_ready(&spec).unwrap();
    assert!(matches!(
        coordinator.door_state(owned.profile_id).unwrap(),
        Some(RuntimeState::Ready { .. })
    ));
    // The boot door binds no session: nothing dispatches until a session confirms.
    assert!(
        coordinator
            .validate_prompt_dispatch(&session("one"), owned.profile_id, spec.epoch)
            .is_err()
    );
}

#[tokio::test]
async fn no_profile_for_the_owner_refuses_the_boot_door() {
    let (_dir, _clock, coordinator) = coordinator();
    let profiles = [oauth_profile(2, 2)];
    assert!(matches!(
        coordinator
            .prepare_startup_door(&profiles, &person(1))
            .await,
        Err(Error::NoEligibleProfile)
    ));
    assert!(matches!(
        coordinator.prepare_startup_door(&[], &person(1)).await,
        Err(Error::NoEligibleProfile)
    ));
    assert_eq!(
        coordinator.door_state(profiles[0].profile_id).unwrap(),
        None
    );
}

#[tokio::test]
async fn failed_start_cannot_be_confirmed_or_retried_before_backoff() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = oauth_profile(1, 1);
    let profiles = [profile];
    let spec = coordinator
        .prepare_startup_door(&profiles, &person(1))
        .await
        .unwrap();
    coordinator
        .fail_door_start(spec.profile_id, spec.epoch)
        .unwrap();
    assert!(coordinator.confirm_startup_door_ready(&spec).is_err());
    assert!(
        coordinator
            .prepare_startup_door(&profiles, &person(1))
            .await
            .is_err()
    );
    clock.advance(Duration::from_secs(1)).unwrap();
    let next = coordinator
        .prepare_startup_door(&profiles, &person(1))
        .await
        .unwrap();
    assert!(next.epoch > spec.epoch);
    assert!(
        coordinator
            .fail_door_start(spec.profile_id, spec.epoch)
            .is_err()
    );
    coordinator.confirm_startup_door_ready(&next).unwrap();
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
        .prepare_startup_door(std::slice::from_ref(&profile), &person(1))
        .await
        .unwrap();
    assert!(!cache.exists(), "boot must remove the stale cache");
    assert!(other.is_dir());
    std::fs::create_dir(&cache).unwrap();
    std::fs::write(&marker, b"live").unwrap();
    let assert_live = || assert_eq!(std::fs::read(&marker).unwrap(), b"live");
    let one = session("one");
    let joined = coordinator
        .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(joined.epoch, start.epoch);
    assert_live();
    coordinator.confirm_startup_door_ready(&start).unwrap();
    coordinator.confirm_launch(&one, &joined).unwrap();
    assert!(matches!(
        adapter.probe_auth_status(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { .. }
    ));
    assert_live();
    adapter.probe_quota(&profile).await.unwrap();
    assert_live();
    let second = coordinator
        .prepare_launch(&profile, &person(1), &session("two"), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(second.epoch, start.epoch);
    assert_live();
    coordinator
        .on_door_crashed(profile.profile_id, start.epoch)
        .unwrap();
    let restore = LaunchMode::RestorePinned {
        session: one.clone(),
    };
    assert!(
        coordinator
            .prepare_launch(&profile, &person(1), &one, restore.clone())
            .await
            .is_err()
    );
    assert_live();
    clock.advance(Duration::from_secs(1)).unwrap();
    let next = coordinator
        .prepare_launch(&profile, &person(1), &one, restore)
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
        .prepare_startup_door(&[profile], &person(1))
        .await
        .unwrap();
    coordinator.confirm_startup_door_ready(&spec).unwrap();
    assert!(outside.is_dir());
}
