use super::*;
use crate::{
    ClaudeAuthStatus, ClaudeCliFuture, ClaudeHomeManager,
    test_fixtures::{commercial, manual_clock, person, personal, private_root},
};
use router_clock::ClockNow as _;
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

type Observed = (AccountProfileId, ProfileQuotaHealth, QuotaUpdateKind, bool);

/// The controller as the coordinator sees it: one selectable profile, and every
/// quota observation recorded.
struct ScriptedPool {
    harness: AccountHarnessKind,
    requester: PersonId,
    profile: AccountProfile,
    /// Further profiles the store knows but never selects.
    others: Vec<AccountProfile>,
    observed: std::sync::Mutex<Vec<Observed>>,
    pinned: std::sync::Mutex<Vec<(SessionRef, AccountProfileId)>>,
    reports: std::sync::Mutex<Vec<Reported>>,
    machine: workspace_ids::MachineId,
}

/// One scoped report as the controller would receive it.
type Reported = (
    ExhaustionScope,
    AccountProfileId,
    Option<String>,
    Vec<SessionRef>,
);

impl ScriptedPool {
    fn new(harness: AccountHarnessKind, profile: AccountProfile) -> Self {
        Self {
            harness,
            requester: person(1),
            profile,
            others: Vec::new(),
            observed: std::sync::Mutex::default(),
            pinned: std::sync::Mutex::default(),
            reports: std::sync::Mutex::default(),
            machine: session("machine").machine_id,
        }
    }
    fn stored(&self, id: AccountProfileId) -> Option<AccountProfile> {
        std::iter::once(&self.profile)
            .chain(&self.others)
            .find(|profile| profile.profile_id == id)
            .cloned()
    }
    fn reports(&self) -> Vec<Reported> {
        self.reports.lock().unwrap().clone()
    }
    fn observed(&self) -> Vec<Observed> {
        self.observed.lock().unwrap().clone()
    }
}

impl ClaudeSessionPool for ScriptedPool {
    type Pending = AccountProfileId;
    type Guard = ();
    type Error = Error;
    fn harness(&self) -> AccountHarnessKind {
        self.harness
    }
    fn requester(&self) -> &PersonId {
        &self.requester
    }
    async fn select_new(
        &self,
        _: &SessionRef,
        _: Option<AccountProfileId>,
    ) -> Result<(AccountProfileId, ()), Error> {
        Ok((self.profile.profile_id, ()))
    }
    async fn acquire_pin(&self, _: &SessionRef) -> Result<(AccountProfileId, ()), Error> {
        Ok((self.profile.profile_id, ()))
    }
    async fn load_profile(&self, id: AccountProfileId) -> Result<Option<AccountProfile>, Error> {
        Ok(self.stored(id))
    }
    async fn observe_quota(
        &self,
        id: AccountProfileId,
        health: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
        is_load_bearing: bool,
    ) -> Result<(), Error> {
        self.observed
            .lock()
            .unwrap()
            .push((id, health, kind, is_load_bearing));
        Ok(())
    }
    async fn select_for_create(&self) -> Result<(AccountProfileId, AccountProfileId), Error> {
        Ok((self.profile.profile_id, self.profile.profile_id))
    }
    async fn pin_created(
        &self,
        session: &SessionRef,
        selected: AccountProfileId,
    ) -> Result<(AccountProfileId, ()), Error> {
        self.pinned
            .lock()
            .unwrap()
            .push((session.clone(), selected));
        Ok((selected, ()))
    }
}

impl ClaudeQuotaSink for ScriptedPool {
    type Error = Error;
    fn machine_id(&self) -> &workspace_ids::MachineId {
        &self.machine
    }
    async fn load_profile(&self, id: AccountProfileId) -> Result<Option<AccountProfile>, Error> {
        Ok(self.stored(id))
    }
    async fn observe(&self, report: ClaudeQuotaReport<'_>) -> Result<(), Error> {
        assert_eq!(report.kind, QuotaUpdateKind::SparseIncremental);
        assert!(report.is_load_bearing);
        self.observed.lock().unwrap().push((
            report.profile_id,
            report.health,
            report.kind,
            report.is_load_bearing,
        ));
        self.reports.lock().unwrap().push((
            report.scope,
            report.profile_id,
            report.limit_id.map(str::to_owned),
            report.affected_sessions.to_vec(),
        ));
        Ok(())
    }
}

#[tokio::test]
async fn the_pool_path_prepares_create_and_restore_for_claude_profiles_only() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let one = session("one");
    let wrong_scope = ScriptedPool::new(AccountHarnessKind::Codex, profile.clone());
    assert!(matches!(
        coordinator.select_and_pin(&wrong_scope, &one, None).await,
        Err(Error::WrongHarness)
    ));
    assert_eq!(coordinator.door_state(profile.profile_id).unwrap(), None);
    let mut codex_profile = profile.clone();
    codex_profile.harness = AccountHarnessKind::Codex;
    let stray = ScriptedPool::new(AccountHarnessKind::Claude, codex_profile);
    assert!(matches!(
        coordinator.select_and_pin(&stray, &one, None).await,
        Err(Error::WrongHarness)
    ));
    let pool = ScriptedPool::new(AccountHarnessKind::Claude, profile.clone());
    let (id, spec, ()) = coordinator.select_and_pin(&pool, &one, None).await.unwrap();
    assert_eq!(
        (id, spec.mode.clone()),
        (profile.profile_id, LaunchMode::Create)
    );
    coordinator.confirm_launch(&one, &spec).unwrap();
    coordinator.on_door_crashed(id, spec.epoch).unwrap();
    _clock.advance(Duration::from_secs(1)).unwrap();
    let (_, restored, ()) = coordinator.restore_pinned(&pool, &one).await.unwrap();
    assert_eq!(
        restored.mode,
        LaunchMode::RestorePinned {
            session: one.clone()
        }
    );
}

/// Runtime reports reach the controller as sparse, load-bearing observations; a
/// usage report without a rate-limit status reaches it not at all.
#[tokio::test]
async fn runtime_reports_become_sparse_load_bearing_observations() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let pool = ScriptedPool::new(AccountHarnessKind::Claude, profile.clone());
    let id = profile.profile_id;
    let reporter = session("reporter");
    coordinator
        .observe_usage_update(&pool, id, &reporter, r#"{"used":10,"size":100}"#)
        .await
        .unwrap();
    assert!(pool.observed().is_empty());
    coordinator
        .observe_usage_update(
            &pool,
            id,
            &reporter,
            r#"{"used":10,"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"seven_day","resetsAt":60}}}"#,
        )
        .await
        .unwrap();
    coordinator
        .record_rate_limit_response(
            &pool,
            id,
            br#"{"status":"rejected","rateLimitType":"five_hour"}"#,
        )
        .await
        .unwrap();
    let observed = pool.observed();
    assert_eq!(observed.len(), 2);
    let now = clock.utc_now().timestamp_millis();
    for (observed_id, health, kind, load_bearing) in observed {
        assert_eq!(observed_id, id);
        assert_eq!(health.observed_at_ms, now);
        assert_eq!(health.ordinary_usage_allowed, Some(false));
        assert_eq!(kind, QuotaUpdateKind::SparseIncremental);
        assert!(load_bearing);
    }
    assert!(matches!(
        coordinator
            .observe_usage_update(
                &pool,
                id,
                &reporter,
                r#"{"_meta":{"_claude/rateLimit":{"status":"?"}}}"#
            )
            .await,
        Err(Error::MalformedUsage { .. })
    ));
}

/// A live report reaches the profile's own pool on this machine, with the
/// reporting session and every session the worker holds as recipients, and the
/// rejected model's limit when the rejection is model-scoped.
#[tokio::test]
async fn a_live_rejection_names_its_pool_its_model_limit_and_every_session_it_reaches() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let pool = ScriptedPool::new(AccountHarnessKind::Claude, profile.clone());
    let id = profile.profile_id;
    let worker = coordinator.prepare_worker_launch(&pool, id).await.unwrap();
    coordinator.confirm_startup_launch(&worker).unwrap();
    let (held, reporter) = (session("held"), session("reporter"));
    coordinator
        .pin_created_session(&pool, &held, worker.epoch, id)
        .await
        .unwrap();
    assert_eq!(*pool.pinned.lock().unwrap(), [(held.clone(), id)]);
    coordinator
        .validate_prompt_dispatch(&held, id, worker.epoch)
        .unwrap();
    for (payload, limit) in [
        (
            r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"seven_day_opus","resetsAt":60}}}"#,
            Some("seven_day_opus".to_owned()),
        ),
        (
            r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","resetsAt":60}}}"#,
            None,
        ),
    ] {
        coordinator
            .observe_usage_update(&pool, id, &reporter, payload)
            .await
            .unwrap();
        let (scope, observed_id, observed_limit, affected) = pool.reports().pop().unwrap();
        assert_eq!(observed_id, id);
        assert_eq!(scope.harness, AccountHarnessKind::Claude);
        assert_eq!(scope.machine_id, pool.machine);
        assert_eq!(scope.eligibility, profile.credential);
        assert_eq!(observed_limit, limit);
        let mut expected = vec![held.clone(), reporter.clone()];
        expected.sort();
        assert_eq!(affected, expected);
    }
}

/// Work reaches a session only while it is live on its own worker's epoch and its
/// profile is open; a load brings back one a crash fenced, on the next epoch.
#[tokio::test]
async fn pinned_sessions_dispatch_only_while_live_and_their_profile_is_open() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let mut pool = ScriptedPool::new(AccountHarnessKind::Claude, profile.clone());
    let id = profile.profile_id;
    let fences = coordinator.fences();
    let worker = coordinator.prepare_worker_launch(&pool, id).await.unwrap();
    coordinator.confirm_startup_launch(&worker).unwrap();
    let cold = session("cold");
    let admitted = async |pool: &ScriptedPool, epoch| {
        coordinator
            .admit_pinned_dispatch(pool, &cold, id, epoch)
            .await
            .is_ok()
    };
    assert!(!admitted(&pool, worker.epoch).await, "never loaded here");
    fences.begin_load(&cold, id, worker.epoch).unwrap();
    assert!(!admitted(&pool, worker.epoch).await, "still loading");
    fences.confirm_load(&cold, id, worker.epoch).unwrap();
    assert!(admitted(&pool, worker.epoch).await);
    for status in [ProfileAdminStatus::Disabled, ProfileAdminStatus::Retired] {
        pool.profile.admin_status = status;
        assert!(!admitted(&pool, worker.epoch).await, "{status:?}");
    }
    pool.profile.admin_status = ProfileAdminStatus::Enabled;

    fences.worker_exited(id, worker.epoch);
    assert!(!admitted(&pool, worker.epoch).await);
    assert!(fences.begin_load(&cold, id, worker.epoch).is_err());
    clock.advance(Duration::from_secs(60)).unwrap();
    let next = coordinator.prepare_worker_launch(&pool, id).await.unwrap();
    coordinator.confirm_startup_launch(&next).unwrap();
    fences.begin_load(&cold, id, next.epoch).unwrap();
    fences.fail_load(&cold, id, next.epoch);
    assert!(fences.confirm_load(&cold, id, next.epoch).is_err());
    fences.begin_load(&cold, id, next.epoch).unwrap();
    fences.confirm_load(&cold, id, next.epoch).unwrap();
    assert!(admitted(&pool, next.epoch).await);
    assert!(!admitted(&pool, worker.epoch).await);
    fences.close_session(&cold);
    assert!(!admitted(&pool, next.epoch).await);
    assert!(coordinator.active_sessions().unwrap().is_empty());
}

/// The last profile of a pool to run out names every session of that pool: also
/// one on a sibling that ran out earlier. Another person's pool on this machine,
/// and a session of another machine, stay out.
#[tokio::test]
async fn a_rejection_reaches_every_session_of_its_pool_and_none_outside_it() {
    let (_dir, _clock, coordinator) = coordinator();
    let (first, second, foreign) = (personal(1, 1), personal(2, 1), personal(3, 2));
    let mut pool = ScriptedPool::new(AccountHarnessKind::Claude, first.clone());
    pool.others = vec![second.clone(), foreign.clone()];
    let mut foreign_pool = ScriptedPool::new(AccountHarnessKind::Claude, foreign.clone());
    foreign_pool.requester = person(2);
    let elsewhere = SessionRef {
        machine_id: String::from(crate::test_fixtures::id(8)).parse().unwrap(),
        ..session("elsewhere")
    };
    let (on_first, on_second) = (session("z-first"), session("a-second"));
    for (pool, profile, sessions) in [
        (&pool, &first, vec![on_first.clone(), elsewhere]),
        (&pool, &second, vec![on_second.clone()]),
        (&foreign_pool, &foreign, vec![session("foreign")]),
    ] {
        let id = profile.profile_id;
        let worker = coordinator.prepare_worker_launch(pool, id).await.unwrap();
        coordinator.confirm_startup_launch(&worker).unwrap();
        for held in sessions {
            coordinator
                .pin_created_session(pool, &held, worker.epoch, id)
                .await
                .unwrap();
        }
    }
    coordinator
        .observe_usage_update(
            &pool,
            second.profile_id,
            &on_second,
            r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","resetsAt":60}}}"#,
        )
        .await
        .unwrap();
    let [(scope, observed_id, _, affected)] = pool.reports().try_into().unwrap();
    assert_eq!(observed_id, second.profile_id);
    assert_eq!(scope.eligibility, second.credential);
    assert_eq!(affected, [on_second, on_first]);
}
