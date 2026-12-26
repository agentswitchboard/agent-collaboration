use super::*;
use crate::{
    ClaudeAuthStatus, ClaudeCliFuture, ClaudeHomeManager, ClaudeLaunchAuth,
    test_fixtures::{api_key_profile, manual_clock, person, personal, private_root},
};
use std::path::Path;
use switchboard_credential_custody::{CustodyStoreId, MemorySecretCustodyBackend};

/// Launches never probe the CLI; a probe here would be a wiring mistake.
struct NoCli;
impl ClaudeCliPort for NoCli {
    fn probe_auth_status<'a>(
        &'a self,
        _: &'a Path,
        _: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        Box::pin(std::future::ready(Err(Error::CliUnavailable)))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Err(Error::CliUnavailable)))
    }
}

fn coordinator() -> (
    tempfile::TempDir,
    Arc<router_clock::ManualClock>,
    ClaudeSessionCoordinator<NoCli>,
) {
    let (dir, root, default_home) = private_root();
    let clock = manual_clock();
    let adapter = ClaudeAccountAdapter::new(
        ClaudeHomeManager::for_router_root(&root, default_home).unwrap(),
        NoCli,
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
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

/// Only its owner's request gets a worker, and only the confirmed worker's epoch serves.
#[tokio::test]
async fn a_worker_serves_a_session_only_after_it_confirms() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = personal(1, 1);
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
    place(&coordinator, &one, id, spec.epoch);
    coordinator
        .validate_prompt_dispatch(&one, id, spec.epoch)
        .unwrap();
    coordinator.validate_warm_dispatch(&one, id).unwrap();
}

#[tokio::test]
async fn a_failed_worker_start_backs_off_the_door_and_never_confirms() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let id = profile.profile_id;
    let spec = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator.on_door_crashed(id, spec.epoch).unwrap();
    assert!(coordinator.confirm_worker_ready(&spec).is_err());
    let cooling = coordinator.door_availability(id).unwrap();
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
            .door_availability(id)
            .unwrap()
            .serves_new_sessions
    );
    let next = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    assert!(next.epoch > spec.epoch);
    coordinator.confirm_worker_ready(&next).unwrap();
}

/// A missing key must not leave the door half-started.
#[tokio::test]
async fn an_unbuildable_specification_releases_the_door_it_started() {
    let (_dir, _clock, coordinator) = coordinator();
    let profile = api_key_profile(2);
    assert!(matches!(
        coordinator
            .prepare_worker_launch(&profile, &person(1))
            .await,
        Err(Error::MissingCredential)
    ));
    assert!(matches!(
        coordinator.door_state(profile.profile_id).unwrap(),
        Some(RuntimeState::Unhealthy { .. })
    ));
}

type Observed = (AccountProfileId, ProfileQuotaHealth, QuotaUpdateKind, bool);

/// The controller as the coordinator sees it: its stored profiles, and every quota
/// observation recorded.
struct ScriptedPool {
    profile: AccountProfile,
    others: Vec<AccountProfile>,
    observed: std::sync::Mutex<Vec<Observed>>,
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
    fn new(profile: AccountProfile) -> Self {
        Self {
            profile,
            others: Vec::new(),
            observed: std::sync::Mutex::default(),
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

/// Runtime reports reach the controller as sparse, load-bearing observations; a
/// usage report without a rate-limit status reaches it not at all.
#[tokio::test]
async fn runtime_reports_become_sparse_load_bearing_observations() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let pool = ScriptedPool::new(profile.clone());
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
        .observe_usage_update(
            &pool,
            id,
            &reporter,
            r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"five_hour"}}}"#,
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
    let pool = ScriptedPool::new(profile.clone());
    let id = profile.profile_id;
    let worker = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator.confirm_worker_ready(&worker).unwrap();
    let (held, reporter) = (session("held"), session("reporter"));
    place(&coordinator, &held, id, worker.epoch);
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
        assert_eq!(scope.owner_person_id, profile.owner_person_id);
        assert_eq!(observed_limit, limit);
        let mut expected = vec![held.clone(), reporter.clone()];
        expected.sort();
        assert_eq!(affected, expected);
    }
}

/// Work reaches a session only while it is live on its own worker's epoch; a load brings back one a crash fenced, on the next epoch.
#[tokio::test]
async fn pinned_sessions_dispatch_only_while_live_on_their_own_worker() {
    let (_dir, clock, coordinator) = coordinator();
    let profile = personal(1, 1);
    let id = profile.profile_id;
    let fences = coordinator.fences();
    let worker = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator.confirm_worker_ready(&worker).unwrap();
    let cold = session("cold");
    let admitted = |epoch| {
        coordinator
            .validate_prompt_dispatch(&cold, id, epoch)
            .is_ok()
    };
    assert!(!admitted(worker.epoch), "never loaded here");
    fences.begin_load(&cold, id, worker.epoch).unwrap();
    assert!(!admitted(worker.epoch), "still loading");
    fences.confirm_load(&cold, id, worker.epoch).unwrap();
    assert!(admitted(worker.epoch));

    fences.worker_exited(id, worker.epoch);
    assert!(!admitted(worker.epoch));
    assert!(fences.begin_load(&cold, id, worker.epoch).is_err());
    clock.advance(Duration::from_secs(60)).unwrap();
    let next = coordinator
        .prepare_worker_launch(&profile, &person(1))
        .await
        .unwrap();
    coordinator.confirm_worker_ready(&next).unwrap();
    fences.begin_load(&cold, id, next.epoch).unwrap();
    fences.fail_load(&cold, id, next.epoch);
    assert!(fences.confirm_load(&cold, id, next.epoch).is_err());
    fences.begin_load(&cold, id, next.epoch).unwrap();
    fences.confirm_load(&cold, id, next.epoch).unwrap();
    assert!(admitted(next.epoch));
    assert!(!admitted(worker.epoch));
    fences.close_session(&cold);
    assert!(!admitted(next.epoch));
    assert!(coordinator.active_sessions().unwrap().is_empty());
}

/// The last profile of a pool to run out names every session of that pool: also
/// one on a sibling that ran out earlier. Another person's pool on this machine,
/// and a session of another machine, stay out.
#[tokio::test]
async fn a_rejection_reaches_every_session_of_its_pool_and_none_outside_it() {
    let (_dir, _clock, coordinator) = coordinator();
    let (first, second, foreign) = (personal(1, 1), api_key_profile(2), personal(3, 2));
    let key = switchboard_credential_custody::HarnessToken::copy_from("test-api-key").unwrap();
    coordinator
        .adapter()
        .seal_api_key(&second, &key)
        .await
        .unwrap();
    let mut pool = ScriptedPool::new(first.clone());
    pool.others = vec![second.clone(), foreign.clone()];
    let elsewhere = SessionRef {
        machine_id: String::from(crate::test_fixtures::id(8)).parse().unwrap(),
        ..session("elsewhere")
    };
    let (on_first, on_second) = (session("z-first"), session("a-second"));
    for (profile, sessions) in [
        (&first, vec![on_first.clone(), elsewhere]),
        (&second, vec![on_second.clone()]),
        (&foreign, vec![session("foreign")]),
    ] {
        let id = profile.profile_id;
        let worker = coordinator
            .prepare_worker_launch(profile, &profile.owner_person_id)
            .await
            .unwrap();
        coordinator.confirm_worker_ready(&worker).unwrap();
        for held in sessions {
            place(&coordinator, &held, id, worker.epoch);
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
    assert_eq!(scope.owner_person_id, second.owner_person_id);
    assert_eq!(affected, [on_second, on_first]);
}

/// A session on a worker, placed as the managed pool does it.
fn place(
    coordinator: &ClaudeSessionCoordinator<impl ClaudeCliPort>,
    session: &SessionRef,
    id: AccountProfileId,
    epoch: DoorEpoch,
) {
    let fences = coordinator.fences();
    fences.begin_load(session, id, epoch).unwrap();
    fences.confirm_load(session, id, epoch).unwrap();
}
