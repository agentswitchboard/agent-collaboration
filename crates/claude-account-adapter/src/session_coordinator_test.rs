use super::*;
use crate::{
    ClaudeAuthStatus, ClaudeCliFuture, ClaudeHomeManager,
    test_fixtures::{commercial, manual_clock, person, personal, private_root},
};
use std::path::Path;
use switchboard_account_contracts::{EpochBoundAppServerLiveness, ProjectionReport};
use switchboard_credential_custody::{
    CustodyStoreId, HeldVaultCustodyPort, MemorySecretCustodyBackend,
};
use zeroize::Zeroizing;

/// Launches never probe the CLI; a probe here would be a wiring mistake.
struct NoCli;
impl ClaudeCliPort for NoCli {
    fn probe_auth_status<'a>(
        &'a self,
        _: &'a Path,
        _: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        Box::pin(std::future::ready(Err(Error::CliUnavailable)))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Err(Error::CliUnavailable)))
    }
    fn project_extensions<'a>(
        &'a self,
        _: &'a Path,
        _: u64,
        _: &'a str,
    ) -> ClaudeCliFuture<'a, ProjectionReport> {
        Box::pin(std::future::ready(Err(Error::ProjectionUnsupported)))
    }
}

fn coordinator() -> (
    tempfile::TempDir,
    Arc<router_clock::ManualClock>,
    ClaudeSessionCoordinator<NoCli, HeldVaultCustodyPort>,
) {
    let (dir, root, default_home) = private_root();
    let clock = manual_clock();
    let adapter = ClaudeAccountAdapter::new(
        ClaudeHomeManager::for_router_root(&root, default_home).unwrap(),
        NoCli,
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        HeldVaultCustodyPort,
        clock.clone(),
    );
    let coordinator = ClaudeSessionCoordinator::new(adapter, clock.clone(), Duration::from_secs(1));
    (dir, clock, coordinator)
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
    let profile = personal(1, 1);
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
    let profile = personal(1, 1);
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

/// A specification that cannot be built (here: no vault seam for a commercial
/// profile) must not leave the door half-started or the session waiting.
#[tokio::test]
async fn an_unbuildable_specification_releases_the_door_it_started() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = commercial(2);
    let one = session("one");
    assert!(matches!(
        coordinator
            .prepare_launch(&profile, &person(1), &one, LaunchMode::Create)
            .await,
        Err(Error::VaultSeamUnavailable)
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
async fn a_runtime_rejection_becomes_health_observed_now() {
    let (_dir, clock, coordinator) = coordinator();
    let health = coordinator
        .runtime_rate_limit_health(br#"{"status":"rejected","rateLimitType":"five_hour"}"#)
        .unwrap();
    assert_eq!(health.observed_at_ms, clock.utc_now().timestamp_millis());
    assert_eq!(health.ordinary_usage_allowed, Some(false));
}

#[tokio::test]
async fn the_boot_door_runs_the_owners_profile_and_readies_only_on_confirmation() {
    let (_dir, _clock, coordinator) = coordinator();
    let mut disabled = personal(1, 1);
    disabled.admin_status = switchboard_account_contracts::ProfileAdminStatus::Disabled;
    let someone_else = personal(2, 2);
    let mut later = personal(3, 1);
    later.created_at_ms = 5;
    let owned = personal(4, 1);
    let profiles = [disabled, someone_else, later, owned.clone(), commercial(5)];
    let spec = coordinator
        .prepare_startup_launch(&profiles, &person(1))
        .await
        .unwrap();
    assert_eq!(
        spec.profile_id, owned.profile_id,
        "own personal, earliest first"
    );
    assert_eq!(spec.mode, LaunchMode::Create);
    assert!(matches!(
        coordinator.door_state(owned.profile_id).unwrap(),
        Some(RuntimeState::Starting { .. })
    ));
    for skipped in [&profiles[0], &profiles[1], &profiles[2], &profiles[4]] {
        assert_eq!(coordinator.door_state(skipped.profile_id).unwrap(), None);
    }
    coordinator.confirm_startup_launch(&spec).unwrap();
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
    let profiles = [personal(2, 2)];
    assert!(matches!(
        coordinator
            .prepare_startup_launch(&profiles, &person(1))
            .await,
        Err(Error::NoEligibleProfile)
    ));
    assert!(matches!(
        coordinator.prepare_startup_launch(&[], &person(1)).await,
        Err(Error::NoEligibleProfile)
    ));
    assert_eq!(
        coordinator.door_state(profiles[0].profile_id).unwrap(),
        None
    );
}

/// A commercial profile with no vault seam cannot build: its boot door fails with
/// backoff and the refusal says why, rather than launching without credentials.
#[tokio::test]
async fn an_unbuildable_boot_profile_fails_its_door_and_refuses() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = commercial(5);
    assert!(matches!(
        coordinator
            .prepare_startup_launch(std::slice::from_ref(&profile), &person(1))
            .await,
        Err(Error::VaultSeamUnavailable)
    ));
    assert!(matches!(
        coordinator.door_state(profile.profile_id).unwrap(),
        Some(RuntimeState::Unhealthy { .. })
    ));
}

#[tokio::test]
async fn a_boot_door_that_failed_cannot_be_confirmed() {
    let (_dir, _clock, coordinator) = coordinator();
    let owned = personal(4, 1);
    let spec = coordinator
        .prepare_startup_launch(std::slice::from_ref(&owned), &person(1))
        .await
        .unwrap();
    coordinator
        .on_door_crashed(spec.profile_id, spec.epoch)
        .unwrap();
    assert!(coordinator.confirm_startup_launch(&spec).is_err());
    assert!(matches!(
        coordinator.door_state(owned.profile_id).unwrap(),
        Some(RuntimeState::Unhealthy { .. })
    ));
}
