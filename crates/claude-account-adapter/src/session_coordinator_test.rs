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
