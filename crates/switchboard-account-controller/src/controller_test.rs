use super::*;
use router_clock::ManualClock;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use switchboard_account_contracts::{
    AccountHarnessKind as Harness, AccountProfile, AccountProfileId as Id, AccountProfileStorePort,
    AccountRouterHookEvent as Event, AccountRouterHookPort, AdapterPortError as Error,
    ExhaustionScope, HarnessAuthMethod, ObservationId, PersonId, ProfileAdminStatus as Admin,
    ProfileIneligibilityReason as Reason, ProfileLabel, ProfileQuotaHealth,
    QuotaRunRateObservation as Observation, QuotaUpdateKind as Kind, QuotaWindow,
    SessionPinStorePort, WeeklyQuotaFloorBps,
};
use switchboard_account_machines::{AccountHealthEffect, PrincipalHealth, SelectionError};
use workspace_ids::SessionRef;

type RuntimeOverride = (PrincipalHealth, bool, Option<i64>);

#[derive(Default)]
struct Fixture {
    profiles: Mutex<BTreeMap<Id, AccountProfile>>,
    pins: Mutex<BTreeMap<SessionRef, Id>>,
    /// Each session's endpoint harness; a session not listed runs Codex.
    session_harnesses: Mutex<BTreeMap<SessionRef, Harness>>,
    samples: Mutex<Vec<(Id, Observation)>>,
    events: Mutex<Vec<Event>>,
    probe_errors: Mutex<BTreeMap<Id, Error>>,
    runtime_override: Mutex<BTreeMap<Id, RuntimeOverride>>,
    probes: AtomicU64,
    entropy_failure: AtomicBool,
    pause_hook: AtomicBool,
    reject: AtomicBool,
    sequence: AtomicU64,
}
#[derive(Clone, Default)]
struct Ports(Arc<Fixture>);
impl AccountProfileStorePort for Ports {
    async fn list_profiles(&self, harness: Harness) -> Result<Vec<AccountProfile>, Error> {
        Ok(self
            .0
            .profiles
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.harness == harness)
            .cloned()
            .collect())
    }
    async fn load_profile(&self, id: Id) -> Result<Option<AccountProfile>, Error> {
        Ok(self.0.profiles.lock().unwrap().get(&id).cloned())
    }
    async fn save_profile(&self, profile: &AccountProfile) -> Result<(), Error> {
        self.0
            .profiles
            .lock()
            .unwrap()
            .insert(profile.profile_id, profile.clone());
        Ok(())
    }
    async fn set_admin_status(&self, id: Id, status: Admin, _: i64) -> Result<(), Error> {
        self.0
            .profiles
            .lock()
            .unwrap()
            .get_mut(&id)
            .ok_or(Error::Unavailable)?
            .admin_status = status;
        Ok(())
    }
    async fn set_credit_usage_policy(
        &self,
        id: Id,
        policy: switchboard_account_contracts::CreditUsagePolicy,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let mut profiles = self.0.profiles.lock().unwrap();
        let profile = profiles
            .get_mut(&id)
            .filter(|row| row.updated_at_ms <= updated_at_ms)
            .ok_or(Error::Unavailable)?;
        profile.credit_usage_policy = policy;
        profile.updated_at_ms = updated_at_ms;
        Ok(())
    }
    async fn set_weekly_floor(
        &self,
        id: Id,
        floor: Option<WeeklyQuotaFloorBps>,
        _: i64,
    ) -> Result<(), Error> {
        self.0
            .profiles
            .lock()
            .unwrap()
            .get_mut(&id)
            .ok_or(Error::Unavailable)?
            .weekly_quota_floor_bps = floor;
        Ok(())
    }
    async fn record_run_rate_observation(
        &self,
        _: ObservationId,
        id: Id,
        obs: Observation,
        _: i64,
    ) -> Result<(), Error> {
        self.0.samples.lock().unwrap().push((id, obs));
        Ok(())
    }
    async fn prune_run_rate_observations(&self, cutoff: i64, limit: u32) -> Result<u64, Error> {
        let mut samples = self.0.samples.lock().unwrap();
        let before = samples.len();
        if cutoff < 0 || limit == 0 {
            return Err(Error::Unavailable);
        }
        samples.sort_by_key(|(_, sample)| sample.observed_at_ms);
        let count = samples
            .iter()
            .take(limit as usize)
            .take_while(|(_, sample)| sample.observed_at_ms < cutoff)
            .count();
        samples.drain(..count);
        Ok((before - samples.len()) as u64)
    }
    async fn load_run_rate_observations(
        &self,
        id: Id,
        since: i64,
    ) -> Result<Vec<Observation>, Error> {
        Ok(self
            .0
            .samples
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(key, o)| (*key == id && o.observed_at_ms >= since).then_some(*o))
            .collect())
    }
}
impl SessionPinStorePort for Ports {
    async fn pinned_profile(&self, session: &SessionRef) -> Result<Option<Id>, Error> {
        Ok(self.0.pins.lock().unwrap().get(session).copied())
    }
    async fn pin_if_absent(&self, session: &SessionRef, profile: Id) -> Result<Id, Error> {
        tokio::task::yield_now().await;
        Ok(*self
            .0
            .pins
            .lock()
            .unwrap()
            .entry(session.clone())
            .or_insert(profile))
    }
    async fn session_harness(&self, session: &SessionRef) -> Result<Harness, Error> {
        Ok(self
            .0
            .session_harnesses
            .lock()
            .unwrap()
            .get(session)
            .copied()
            .unwrap_or(Harness::Codex))
    }
}
impl AccountRouterHookPort for Ports {
    async fn emit(&self, event: Event) -> Result<(), Error> {
        if self.0.pause_hook.swap(false, Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        if self.0.reject.swap(false, Ordering::SeqCst) {
            return Err(Error::Unavailable);
        }
        self.0.events.lock().unwrap().push(event);
        Ok(())
    }
}
struct SixthHarness {
    initial_used: u8,
    fixture: Arc<Fixture>,
}
impl AccountAdapterRegistry for SixthHarness {
    async fn runtime_status(&self, profile: &AccountProfile) -> Result<RuntimeStatus, Error> {
        self.fixture.probes.fetch_add(1, Ordering::Relaxed);
        if matches!(profile.admin_status, Admin::Disabled | Admin::Retired) {
            return Err(Error::Unavailable);
        }
        let (principal, runtime_alive, cooldown_until_ms) = self
            .fixture
            .runtime_override
            .lock()
            .unwrap()
            .get(&profile.profile_id)
            .copied()
            .unwrap_or((PrincipalHealth::Authenticated, true, None));
        Ok(RuntimeStatus {
            principal,
            runtime_alive,
            cooldown_until_ms,
        })
    }
    async fn initial_quota(&self, profile: &AccountProfile) -> Result<ProfileQuotaHealth, Error> {
        self.fixture.probes.fetch_add(1, Ordering::Relaxed);
        if let Some(error) = self
            .fixture
            .probe_errors
            .lock()
            .unwrap()
            .get(&profile.profile_id)
        {
            return Err(*error);
        }
        Ok(quota(self.initial_used))
    }
}
fn quota(used: u8) -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        observed_at_ms: 100,
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        windows: vec![QuotaWindow::from_minutes(10080, used, Some(1100)).unwrap()],
        ..Default::default()
    }
}
fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(100).unwrap(),
    ))
}
fn controller(
    ports: &Ports,
    initial_used: u8,
) -> AccountController<Ports, Ports, Ports, SixthHarness> {
    controller_at(ports, initial_used, clock())
}
fn controller_at(
    ports: &Ports,
    initial_used: u8,
    clock: Arc<ManualClock>,
) -> AccountController<Ports, Ports, Ports, SixthHarness> {
    let state = ports.0.clone();
    AccountController::new(
        clock,
        move || {
            if state.entropy_failure.load(Ordering::SeqCst) {
                return Err(Error::Unavailable);
            }
            let mut bytes = [0; 10];
            bytes[2..]
                .copy_from_slice(&state.sequence.fetch_add(1, Ordering::Relaxed).to_be_bytes());
            Ok(bytes)
        },
        ports.clone(),
        ports.clone(),
        ports.clone(),
        SixthHarness {
            initial_used,
            fixture: ports.0.clone(),
        },
        10_000,
    )
}
fn scope(owner: u8) -> (PersonId, ExhaustionScope) {
    let person: PersonId = String::from(Id::new_v7(1, [owner; 10])).parse().unwrap();
    (
        person.clone(),
        ExhaustionScope {
            machine_id: String::from(Id::new_v7(2, [1; 10])).parse().unwrap(),
            harness: Harness::Codex,
            owner_person_id: person,
        },
    )
}
fn session(scope: &ExhaustionScope, name: &str) -> SessionRef {
    SessionRef {
        machine_id: scope.machine_id.clone(),
        session_id: name.parse().unwrap(),
    }
}
async fn add(ports: &Ports, scope: &ExhaustionScope, key: u8) -> Id {
    add_profile_with_auth(ports, scope, key, HarnessAuthMethod::OAuth).await
}
async fn add_profile_with_auth(
    ports: &Ports,
    scope: &ExhaustionScope,
    key: u8,
    auth_method: HarnessAuthMethod,
) -> Id {
    let id = Id::new_v7(u64::from(key), [key; 10]);
    ports
        .save_profile(&AccountProfile {
            profile_id: id,
            harness: scope.harness,
            label: ProfileLabel::try_from(key.to_string()).unwrap(),
            owner_person_id: scope.owner_person_id.clone(),
            auth_method,
            local_principal_digest: None,
            admin_status: Admin::Enabled,
            principal_slot_id: None,
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    id
}

#[path = "cache_warm_test.rs"]
mod cache_warm_tests;
#[path = "live_turn_policy_test.rs"]
mod live_turn_policy_tests;
#[path = "pool_status_test.rs"]
mod pool_status_tests;
#[path = "quota_refresh_test.rs"]
mod quota_refresh_tests;

#[path = "harness_binding_test.rs"]
mod harness_binding_tests;

#[path = "created_session_test.rs"]
mod created_session_tests;

#[path = "quota_history_test.rs"]
mod quota_history_tests;

#[path = "pinned_credit_test.rs"]
mod pinned_credit_tests;

#[tokio::test]
async fn weekly_floor_cannot_authorize_pinned_credits_on_an_exhausted_week() {
    pinned_credit_tests::check_pinned_turns(quota(100), Reason::BelowWeeklyQuotaFloor).await;
}

#[tokio::test]
async fn weekly_floor_cannot_authorize_pinned_credits_without_an_active_week() {
    let short = QuotaWindow::from_minutes(300, 100, Some(1100)).unwrap();
    let reset_week = QuotaWindow::from_minutes(10_080, 100, Some(100)).unwrap();
    for windows in [vec![short], vec![short, reset_week]] {
        // Without credits or an active week, D6 reports the exhausted short window.
        let exhausted = ProfileQuotaHealth {
            windows,
            ..quota(0)
        };
        pinned_credit_tests::check_pinned_turns(exhausted, Reason::RateLimitReached).await;
    }
}

#[tokio::test]
async fn sixth_harness_balances_concurrent_creates_and_never_reselects_a_pin() {
    let ports = Ports::default();
    let (person, scope) = scope(1);
    let request = personal_pool(&person, &scope);
    let first = add(&ports, &scope, 1).await;
    let second = add(&ports, &scope, 2).await;
    let controller = controller(&ports, 0);
    let a = session(&scope, "a");
    let b = session(&scope, "b");
    let (x, y) = tokio::join!(
        controller.select_and_pin_new_session(&request, &a, None, true),
        controller.select_and_pin_new_session(&request, &b, None, true)
    );
    let (p, _one) = x.unwrap();
    let (q, _two) = y.unwrap();
    assert_ne!(p, q);
    assert!([first, second].contains(&p));
    controller
        .observe_quota(&request, p, quota(100), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    let (pinned, _warm) = controller
        .acquire_pinned_session(&request, &a, false)
        .await
        .unwrap();
    assert_eq!(pinned, p);
    let (winner, _three) = controller
        .select_and_pin_new_session(&request, &session(&scope, "c"), Some(p), true)
        .await
        .unwrap();
    assert_eq!(winner, q);
    {
        let events = ports.0.events.lock().unwrap();
        let [
            Event::SessionPinnedAccountExhausted {
                profile_id,
                failover_headroom_available,
                time_until_reset_ms,
                ..
            },
            Event::AccountFailoverTriggered {
                from_profile_id,
                to_profile_id,
                load_snapshot,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("unexpected hooks {events:?}")
        };
        assert_eq!((*profile_id, *from_profile_id, *to_profile_id), (p, p, q));
        assert!(*failover_headroom_available);
        assert_eq!(*time_until_reset_ms, Some(1000));
        assert_eq!(load_snapshot.len(), 2);
        assert!(
            load_snapshot
                .iter()
                .all(|(_, load)| load.active_sessions == 1 && load.five_min_load_units == 1)
        );
    }
    controller
        .set_admin_status(p, Admin::Draining)
        .await
        .unwrap();
    assert_eq!(
        controller
            .acquire_pinned_session(&request, &a, false)
            .await
            .unwrap()
            .0,
        p
    );
    controller
        .set_admin_status(p, Admin::Disabled)
        .await
        .unwrap();
    assert!(matches!(
        controller.acquire_pinned_session(&request, &a, false).await,
        Err(ControllerError::Pinned(_))
    ));
    assert_eq!(ports.pinned_profile(&a).await.unwrap(), Some(p));
    let (other, _guard) = controller
        .select_and_pin_new_session(&request, &session(&scope, "after-disable"), None, true)
        .await
        .unwrap();
    assert_eq!(other, q);
}

#[test]
fn scoped_exhaustion_histories_recover_only_after_a_full_read() {
    use hegel::generators as gs;
    use reach_test_support::ReachTracker;
    let mut reach = ReachTracker::new(&[
        "isolated", "repeated", "restart", "sparse", "recovery", "neutral", "floor", "refused",
    ]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    hegel::Hegel::new(|case| {
        let seed = case.draw(gs::integers::<u8>());
        let repeats = case.draw(gs::integers::<u8>().min_value(1).max_value(6));
        let recovered = case.draw(gs::integers::<u8>().max_value(80));
        rt.block_on(async {
            exercise_scope(seed, repeats, recovered, &mut reach).await;
        });
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("episode histories: {reach:?}");
    reach.assert_all_reached();
}

async fn exercise_scope(
    seed: u8,
    repeats: u8,
    recovered: u8,
    reach: &mut reach_test_support::ReachTracker,
) {
    let ports = Ports::default();
    let (person, own) = scope(seed);
    let (_, other) = scope(!seed);
    let id = add(&ports, &own, 1).await;
    let sibling = add(&ports, &other, 2).await;
    let a = session(&own, "a");
    let b = session(&other, "b");
    ports.pin_if_absent(&a, id).await.unwrap();
    ports.pin_if_absent(&b, sibling).await.unwrap();
    let active = [a.clone(), b];
    let req = PoolRequest {
        scope: &own,
        requester: &person,
        limit_id: None,
        active_sessions: &active,
    };
    let initial = controller(&ports, 0);
    assert!(initial.set_weekly_floor(id, Some(1501)).await.is_err());
    reach.mark("refused");
    initial.set_weekly_floor(id, Some(1500)).await.unwrap();
    initial
        .observe_quota(&req, id, quota(90), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    {
        let events = ports.0.events.lock().unwrap();
        let [
            Event::AllAccountsExhausted {
                scope,
                affected_sessions,
                per_profile_breakdowns,
                time_until_earliest_reset_ms,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected one exhaustion edge")
        };
        assert_eq!(*scope, own);
        assert_eq!(affected_sessions, std::slice::from_ref(&a));
        assert_eq!(*time_until_earliest_reset_ms, Some(1000));
        assert_eq!(per_profile_breakdowns.len(), 1);
        let breakdown = &per_profile_breakdowns[0];
        assert_eq!(breakdown.profile_id, id);
        assert_eq!(
            breakdown.reason,
            switchboard_account_contracts::ProfileIneligibilityReason::BelowWeeklyQuotaFloor
        );
        assert_eq!(breakdown.windows[0].time_until_reset_ms, Some(1000));
        assert_eq!(breakdown.windows[0].remaining_percent, 10);
    }
    reach.mark("floor");
    reach.mark("isolated");
    let restarted = controller(&ports, 100);
    for _ in 0..repeats {
        let result = restarted
            .select_and_pin_new_session(&req, &session(&own, "new"), None, true)
            .await;
        assert!(matches!(result, Err(ControllerError::Selection(_))));
    }
    assert_eq!(ports.0.events.lock().unwrap().len(), 2);
    reach.mark("restart");
    if repeats > 1 {
        reach.mark("repeated");
    }
    let effects = restarted
        .observe_quota(&req, id, quota(recovered), Kind::SparseIncremental, false)
        .await
        .unwrap();
    assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
    assert_eq!(ports.0.events.lock().unwrap().len(), 2);
    reach.mark("sparse");
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    reach.mark("neutral");
    restarted
        .observe_quota(&req, id, quota(recovered), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    let events = ports.0.events.lock().unwrap();
    let [
        Event::AllAccountsExhausted {
            episode_id: old, ..
        },
        Event::AllAccountsExhausted {
            episode_id: current,
            ..
        },
        Event::PoolRecovered {
            episode_id,
            healthy_count,
            scope,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected restart and recovery")
    };
    assert_ne!(old, current);
    assert_eq!(current, episode_id);
    assert_eq!(*scope, own);
    assert_eq!(*healthy_count, 1);
    reach.mark("recovery");
}

#[tokio::test]
async fn failed_exhaustion_dispatch_remains_retryable() {
    let ports = Ports::default();
    let (person, scope) = scope(5);
    let id = add(&ports, &scope, 1).await;
    let req = personal_pool(&person, &scope);
    let ctrl = controller(&ports, 0);
    ports.0.reject.store(true, Ordering::SeqCst);
    assert!(matches!(
        ctrl.observe_quota(&req, id, quota(100), Kind::AuthoritativeFull, true)
            .await,
        Err(ControllerError::Port(_))
    ));
    ctrl.observe_quota(&req, id, quota(100), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    assert!(matches!(
        &ports.0.events.lock().unwrap()[..],
        [Event::AllAccountsExhausted { .. }]
    ));
}

#[tokio::test]
async fn a_contended_create_uses_the_durable_winner_and_releases_the_losing_reservation() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let (_, foreign) = scope(2);
    let request = personal_pool(&person, &own);
    let first = add(&ports, &own, 1).await;
    let second = add(&ports, &own, 2).await;
    let forbidden = add(&ports, &foreign, 3).await;
    let ctrl = controller(&ports, 0);
    let target = session(&own, "race");
    {
        let create = ctrl.select_and_pin_new_session(&request, &target, None, true);
        tokio::pin!(create);
        // The pin port yields once after selection and before the conditional write.
        std::future::poll_fn(|cx| {
            assert!(create.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        ports.0.pins.lock().unwrap().insert(target.clone(), second);
        let (winner, guard) = create.await.unwrap();
        assert_eq!(winner, second);
        assert_ne!(winner, first);
        drop(guard);
    }
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(second));
    let other = session(&own, "wrong-owner");
    ports
        .0
        .pins
        .lock()
        .unwrap()
        .insert(other.clone(), forbidden);
    assert!(matches!(
        ctrl.acquire_pinned_session(&request, &other, true).await,
        Err(ControllerError::OutsideScope)
    ));
    ctrl.observe_quota(&request, first, quota(100), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    ctrl.observe_quota(&request, second, quota(100), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    let events = ports.0.events.lock().unwrap();
    let [Event::AllAccountsExhausted { load_snapshot, .. }] = events.as_slice() else {
        panic!("missing exhaustion snapshot")
    };
    assert_eq!(load_snapshot.len(), 2);
    for (id, load) in load_snapshot {
        assert_eq!(load.in_flight_reservations, 0);
        assert_eq!(load.active_sessions, 0);
        assert_eq!(load.five_min_load_units, u32::from(*id == second));
    }
}

#[tokio::test]
async fn shared_controller_observes_quota_and_publishes_health_to_other_handles() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let id = add(&ports, &own, 1).await;
    let controller = Arc::new(controller(&ports, 0));
    let observer = Arc::clone(&controller);
    let target = session(&own, "after-observation");
    let request = personal_pool(&person, &own);
    assert_eq!(controller.quota_health(id).unwrap(), None);
    let observed = observer.observe_quota(&request, id, quota(100), Kind::AuthoritativeFull, true);
    fn assert_send<T: Send>(_: &T) {}
    assert_send(&observed);
    observed.await.unwrap();
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    assert_eq!(controller.quota_health(id).unwrap(), Some(quota(100)));
    assert!(matches!(
        controller
            .select_and_pin_new_session(&request, &target, None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
    assert_eq!(ports.0.events.lock().unwrap().len(), 1);
}

fn personal_pool<'a>(person: &'a PersonId, own: &'a ExhaustionScope) -> PoolRequest<'a> {
    PoolRequest {
        scope: own,
        requester: person,
        limit_id: None,
        active_sessions: &[],
    }
}

#[tokio::test]
async fn failed_probe_is_local_to_one_profile_during_selection_and_observation() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let unavailable = add(&ports, &own, 1).await;
    let healthy = add(&ports, &own, 2).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(unavailable, Error::Unavailable);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "healthy-sibling");
    let (winner, _guard) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
        .unwrap();
    assert_eq!(winner, healthy);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(healthy));
    ctrl.observe_quota(&req, healthy, quota(25), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    assert!(ports.0.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_probes_report_each_profile_and_allow_a_later_retry() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let ids = [add(&ports, &own, 1).await, add(&ports, &own, 2).await];
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .extend(ids.map(|id| (id, Error::Unavailable)));
    let ctrl = controller(&ports, 0);
    let target = session(&own, "retry");
    let Err(ControllerError::Selection(SelectionError::NoHealthyProfile {
        per_profile_reasons,
        earliest_reset_at_ms,
        ..
    })) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
    else {
        panic!("expected scoped selection refusal");
    };
    assert_eq!(
        per_profile_reasons,
        BTreeMap::from(ids.map(|id| (id, Reason::QuotaUnavailable)))
    );
    assert_eq!(earliest_reset_at_ms, None);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);
    {
        let events = ports.0.events.lock().unwrap();
        let [
            Event::AllAccountsExhausted {
                per_profile_breakdowns,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("missing exhaustion hook")
        };
        assert_eq!(per_profile_breakdowns.len(), 2);
        assert!(
            per_profile_breakdowns
                .iter()
                .all(|b| b.reason == Reason::QuotaUnavailable && b.windows.is_empty())
        );
    }
    ports.0.probe_errors.lock().unwrap().remove(&ids[1]);
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        ids[1]
    );
}

#[tokio::test]
async fn unsupported_probe_allows_a_session_until_an_explicit_429() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(id, Error::NotSupported);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "unmetered");
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        id
    );
    let blocked = ProfileQuotaHealth {
        observed_at_ms: 100,
        rate_limit_reached_type: Some(
            switchboard_account_contracts::RateLimitReachedType::AccountQuota,
        ),
        ..Default::default()
    };
    ctrl.observe_quota(&req, id, blocked, Kind::SparseIncremental, true)
        .await
        .unwrap();
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &session(&own, "after-429"), None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
}

#[tokio::test]
async fn hook_failure_keeps_selection_details_and_retries_the_exhaustion_notice() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 100);
    let target = session(&own, "blocked");
    ports.0.reject.store(true, Ordering::SeqCst);
    for expected_count in [0, 1] {
        assert!(matches!(
            ctrl.select_and_pin_new_session(&req, &target, None, true)
                .await,
            Err(ControllerError::Selection(
                SelectionError::NoHealthyProfile {
                    earliest_reset_at_ms: Some(1100),
                    time_until_earliest_reset_ms: Some(1000),
                    ..
                }
            ))
        ));
        assert_eq!(ports.0.events.lock().unwrap().len(), expected_count);
    }
}

#[tokio::test]
async fn hook_failures_keep_failover_and_sticky_acquisition_successful() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let old = add(&ports, &own, 1).await;
    let healthy = add(&ports, &own, 2).await;
    let ctrl = controller(&ports, 0);
    let pinned = session(&own, "sticky");
    let target = session(&own, "failover");
    ports.pin_if_absent(&pinned, old).await.unwrap();
    ctrl.observe_quota(&req, old, quota(100), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    ports.0.reject.store(true, Ordering::SeqCst);
    let (winner, _new) = ctrl
        .select_and_pin_new_session(&req, &target, Some(old), true)
        .await
        .unwrap();
    assert_eq!(winner, healthy);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(healthy));
    assert!(!ports.0.reject.load(Ordering::SeqCst));
    ports.0.reject.store(true, Ordering::SeqCst);
    let (pin, _existing) = ctrl
        .acquire_pinned_session(&req, &pinned, true)
        .await
        .unwrap();
    assert_eq!(pin, old);
    assert!(!ports.0.reject.load(Ordering::SeqCst));
    ctrl.set_admin_status(healthy, Admin::Disabled)
        .await
        .unwrap();
    ports.0.reject.store(true, Ordering::SeqCst);
    assert_eq!(
        ctrl.acquire_pinned_session(&req, &pinned, false)
            .await
            .unwrap()
            .0,
        old
    );
    assert!(matches!(
        ports.0.events.lock().unwrap().as_slice(),
        [Event::SessionPinnedAccountExhausted {
            failover_headroom_available: false,
            ..
        }]
    ));
}

#[tokio::test]
async fn pending_exhaustion_cannot_be_overtaken_by_recovery() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 0);
    let observe = |used| ctrl.observe_quota(&req, id, quota(used), Kind::AuthoritativeFull, true);
    let pause = |used| {
        ports.0.pause_hook.store(true, Ordering::SeqCst);
        let mut future = Box::pin(observe(used));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert!(!ports.0.pause_hook.load(Ordering::SeqCst));
        future
    };

    // A cancelled opening releases its claim so the same observation can retry.
    drop(pause(100));
    let opening = pause(100);
    observe(100).await.unwrap();
    observe(0).await.unwrap();
    assert!(ports.0.events.lock().unwrap().is_empty());
    opening.await.unwrap();

    // Neither edge can overtake a pending close. Cancellation preserves the episode.
    let closing = pause(0);
    observe(0).await.unwrap();
    observe(100).await.unwrap();
    assert_eq!(ports.0.events.lock().unwrap().len(), 1);
    drop(closing);
    ports.0.reject.store(true, Ordering::SeqCst);
    assert!(matches!(
        observe(0).await,
        Err(ControllerError::Port(Error::Unavailable))
    ));
    observe(0).await.unwrap();
    let events = ports.0.events.lock().unwrap();
    let [
        Event::AllAccountsExhausted {
            episode_id: first, ..
        },
        Event::PoolRecovered {
            episode_id: second, ..
        },
    ] = events.as_slice()
    else {
        panic!("expected ordered open and recovery");
    };
    assert_eq!(first, second);
}

#[tokio::test]
async fn selection_after_floor_clear_rearms_the_next_episode() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 90);
    ctrl.set_weekly_floor(id, Some(1500)).await.unwrap();
    let target = session(&own, "new");
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
    ctrl.set_weekly_floor(id, None).await.unwrap();
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        id
    );
    ctrl.set_weekly_floor(id, Some(1500)).await.unwrap();
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &session(&own, "another"), None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
    let events = ports.0.events.lock().unwrap();
    let [
        Event::AllAccountsExhausted {
            episode_id: first, ..
        },
        Event::PoolRecovered {
            episode_id: recovered,
            healthy_count: 1,
            ..
        },
        Event::AllAccountsExhausted {
            episode_id: second, ..
        },
    ] = events.as_slice()
    else {
        panic!("expected two exhaustion episodes separated by recovery");
    };
    assert_eq!(first, recovered);
    assert_ne!(first, second);
}
