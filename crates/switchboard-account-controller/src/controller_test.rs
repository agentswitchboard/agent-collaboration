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
    CredentialClass, ExhaustionScope, ObservationId, PersonId, ProfileAdminStatus as Admin,
    ProfileHomeKind, ProfileLabel, ProfileQuotaHealth, QuotaRunRateObservation as Observation,
    QuotaUpdateKind as Kind, QuotaWindow, SessionPinStorePort, WeeklyQuotaFloorBps,
};
use switchboard_account_machines::{AccountHealthEffect, PrincipalHealth};
use workspace_ids::SessionRef;

#[derive(Default)]
struct Fixture {
    profiles: Mutex<BTreeMap<Id, AccountProfile>>,
    pins: Mutex<BTreeMap<SessionRef, Id>>,
    samples: Mutex<Vec<(Id, Observation)>>,
    events: Mutex<Vec<Event>>,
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
}
impl AccountRouterHookPort for Ports {
    async fn emit(&self, event: Event) -> Result<(), Error> {
        if self.0.reject.swap(false, Ordering::SeqCst) {
            return Err(Error::Unavailable);
        }
        self.0.events.lock().unwrap().push(event);
        Ok(())
    }
}
struct SixthHarness {
    initial_used: u8,
}
impl AccountAdapterRegistry for SixthHarness {
    async fn runtime_status(&self, profile: &AccountProfile) -> Result<RuntimeStatus, Error> {
        if matches!(profile.admin_status, Admin::Disabled | Admin::Retired) {
            return Err(Error::Unavailable);
        }
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }
    async fn initial_quota(&self, _: &AccountProfile) -> Result<ProfileQuotaHealth, Error> {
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
fn controller(
    ports: &Ports,
    initial_used: u8,
) -> AccountController<Ports, Ports, Ports, SixthHarness> {
    let state = ports.0.clone();
    AccountController::new(
        Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp_millis(100).unwrap(),
        )),
        move || {
            let mut bytes = [0; 10];
            bytes[2..]
                .copy_from_slice(&state.sequence.fetch_add(1, Ordering::Relaxed).to_be_bytes());
            bytes
        },
        ports.clone(),
        ports.clone(),
        ports.clone(),
        SixthHarness { initial_used },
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
            eligibility: CredentialClass::Personal {
                owner_person_id: person,
            },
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
    let id = Id::new_v7(u64::from(key), [key; 10]);
    ports
        .save_profile(&AccountProfile {
            profile_id: id,
            harness: scope.harness,
            label: ProfileLabel::try_from(key.to_string()).unwrap(),
            home: ProfileHomeKind::ManagedIsolated,
            credential: scope.eligibility.clone(),
            admin_status: Admin::Enabled,
            principal_slot_id: None,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn sixth_harness_balances_concurrent_creates_and_never_reselects_a_pin() {
    let ports = Ports::default();
    let (person, scope) = scope(1);
    let request = PoolRequest {
        scope: &scope,
        requester: &person,
        limit_id: None,
        active_sessions: &[],
    };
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
    let req = PoolRequest {
        scope: &scope,
        requester: &person,
        limit_id: None,
        active_sessions: &[],
    };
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
    let request = PoolRequest {
        scope: &own,
        requester: &person,
        limit_id: None,
        active_sessions: &[],
    };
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
    let request = PoolRequest {
        scope: &own,
        requester: &person,
        limit_id: None,
        active_sessions: &[],
    };
    let observed = observer.observe_quota(&request, id, quota(100), Kind::AuthoritativeFull, true);
    fn assert_send<T: Send>(_: &T) {}
    assert_send(&observed);
    observed.await.unwrap();
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    assert!(matches!(
        controller
            .select_and_pin_new_session(&request, &target, None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
    assert_eq!(ports.0.events.lock().unwrap().len(), 1);
}
