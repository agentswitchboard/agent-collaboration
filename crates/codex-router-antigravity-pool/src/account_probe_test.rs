use super::{
    AccountSlotEffect, AccountSlotEvent, AccountSlotMachine, AccountSlotRefusal, AccountSlotTable,
    AntigravityAccountPool, AntigravityCliPort, AsyncSqliteStateStore, DoorEpoch,
    EnrolledPrincipal, ModelFamily, PoolError, PromptFenceAction, lock,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    Probe, ProbeUnavailable, Usage, UsageBucket,
};
use codex_router_state::antigravity_accounts::{
    AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, ReauthResult,
    new_identity,
};
use futures_util::FutureExt;
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        RemoteEffect, RestoreDisposition, RestoreFailure, RestorePhase, RestoreResult, RunAttempt,
        SessionOwnerReply,
    },
};
use router_clock::{ManualClock, RuntimeClock};
use state_machine_core::TransitionError;
use std::time::Duration;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;
use uuid::Uuid;

#[path = "cold_profiles_fixture.rs"]
mod cold_profiles_fixture;
#[path = "create_wait_test.rs"]
mod create_wait;
use cold_profiles_fixture::profiles;

fn bind_profiles(pool: &AntigravityAccountPool, ids: [Uuid; 2]) {
    for (id, epoch) in ids.into_iter().zip([DoorEpoch(1), DoorEpoch(2)]) {
        pool.record_boot_state(id, AccountSlotMachine::live_at_boot(0, epoch, 0))
            .unwrap();
    }
}

fn test_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new("2026-12-12T00:00:00Z".parse().unwrap()))
}

async fn enrolled_profiles(
    clock: Arc<ManualClock>,
    cli: Arc<dyn AntigravityCliPort>,
) -> (tempfile::TempDir, Arc<AntigravityAccountPool>, [Uuid; 2]) {
    let root = tempfile::tempdir().unwrap();
    let store = AsyncSqliteStateStore::open(&codex_router_state::provider_proxy_database_path(
        root.path(),
    ))
    .await
    .unwrap();
    let mut ids = [(); 2].map(|()| AntigravityAccountId::new(clock.utc_now()).unwrap());
    // The invalid principal sorts after the eligible profile even though auth errors arrive first.
    ids.sort_by_key(|id| std::cmp::Reverse(id.uuid()));
    for (label, id) in ["first", "second"].into_iter().zip(ids) {
        let dir = root.path().join(label);
        std::fs::create_dir(&dir).unwrap();
        store
            .register_antigravity_account(
                id,
                &AntigravityAccountLabel::parse(label).unwrap(),
                &AntigravityProfileHome::parse(&dir).unwrap(),
                &EnrolledPrincipal::from_status(label).unwrap(),
                clock.utc_now(),
            )
            .await
            .unwrap();
    }
    store.close().await.unwrap();
    let pool = AntigravityAccountPool::open(root.path().to_owned(), clock, cli)
        .await
        .unwrap();
    (root, pool, ids.map(|id| id.uuid()))
}

#[tokio::test]
async fn both_profiles_start_status_and_usage_before_any_probe_can_finish() {
    let (_root, pool, [wrong, valid]) = profiles(0.5).await;
    let held = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    assert_eq!(held.id(), valid);
    let state = lock(&pool.state);
    assert!(
        state
            .profiles
            .get(&wrong)
            .is_none_or(|profile| profile.snapshot.is_none())
    );
    assert!(state.profiles[&valid].snapshot.is_some());
}

#[tokio::test]
async fn mixed_quota_and_auth_refusals_keep_id_order_and_the_original_auth_error() {
    let (_root, pool, [wrong, empty]) = profiles(0.0).await;
    assert!(empty < wrong);
    let Err(PoolError::NoEligible(reason)) = pool.select_and_reserve(ModelFamily::Gemini).await
    else {
        panic!("an empty profile and a mismatched profile cannot admit a create");
    };
    let auth = PoolError::Authentication("first".into());
    assert_eq!(
        reason,
        format!("second (QuotaExhausted(None)), first ({auth})")
    );
}

#[tokio::test]
async fn prompt_fence_restores_only_a_previously_live_pin_with_no_owner() {
    let (_root, pool, [id, other]) = profiles(0.5).await;
    pool.record_pin("saved".into(), id).unwrap();
    assert_eq!(
        pool.prompt_fence_action(id, "saved", false),
        PromptFenceAction::UseActive
    );
    pool.record_live(id, "saved".into());
    assert_eq!(
        pool.prompt_fence_action(id, "saved", true),
        PromptFenceAction::UseActive
    );
    assert_eq!(
        pool.prompt_fence_action(other, "saved", false),
        PromptFenceAction::UseActive
    );
    assert_eq!(
        pool.prompt_fence_action(id, "saved", false),
        PromptFenceAction::RestorePinned
    );
    let reply = |disposition| {
        SessionOwnerReply::RestoreFinished(RestoreResult {
            attempt: RunAttempt {
                generation: SessionGeneration::from_number(1),
                attempt: LoadAttempt(id),
            },
            phase: RestorePhase::Attempted,
            disposition,
            observed: Default::default(),
            replay: None,
        })
    };
    let restored = reply(RestoreDisposition::Restored {
        earlier_unanswered: false,
    });
    pool.prompt_restore_decision(Some(&restored)).unwrap();
    let retired = reply(RestoreDisposition::Retired {
        failure: RestoreFailure::NotEnqueued,
        remote: RemoteEffect::None,
    });
    assert!(matches!(
        pool.prompt_restore_decision(Some(&retired)),
        Err(PoolError::Unavailable)
    ));
    assert!(matches!(
        pool.prompt_restore_decision(None),
        Err(PoolError::Unavailable)
    ));
    pool.retire_session("saved");
    assert_eq!(
        pool.prompt_fence_action(id, "saved", false),
        PromptFenceAction::UseActive
    );
}

#[derive(Default)]
enum StatusResponse {
    #[default]
    Enrolled,
    Failed,
    SignedOut,
    Principal(&'static str),
    Stalled,
}

#[derive(Default)]
struct ProfileProbes {
    usage_calls: AtomicUsize,
    calls: AtomicUsize,
    response: StatusResponse,
    entered: Notify,
}

impl AntigravityCliPort for ProfileProbes {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.response {
                StatusResponse::Enrolled => {
                    Ok(Some(home.file_name().unwrap().to_str().unwrap().to_owned()))
                }
                StatusResponse::Failed => Err(ProbeUnavailable),
                StatusResponse::SignedOut => Ok(None),
                StatusResponse::Principal(name) => Ok(Some(name.to_owned())),
                StatusResponse::Stalled => {
                    self.entered.notify_one();
                    std::future::pending().await
                }
            }
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move {
            self.usage_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Usage {
                gemini: Some(vec![UsageBucket {
                    id: "gemini-weekly".into(),
                    window: "weekly".into(),
                    remaining_fraction: if home.ends_with("first") { 0.9 } else { 0.8 },
                    reset_time: None,
                    disabled: false,
                }]),
                third_party: None,
            })
        })
    }
}

#[tokio::test]
async fn pinned_dispatch_verifies_once_per_valid_revision_but_create_always_probes() {
    let cli = Arc::new(ProfileProbes::default());
    let clock = test_clock();
    let (_root, pool, ids @ [id, _]) = enrolled_profiles(clock.clone(), cli.clone()).await;
    bind_profiles(&pool, ids);
    let revision = pool.dispatch_lease(id).await.unwrap().revision;
    assert_eq!(cli.calls.load(Ordering::SeqCst), 1);
    assert_eq!(pool.dispatch_lease(id).await.unwrap().revision, revision);
    assert_eq!(cli.calls.load(Ordering::SeqCst), 1);
    let account = AntigravityAccountId::try_from(id).unwrap();
    let now = clock.utc_now();
    let attempt = new_identity(now).unwrap();
    pool.store
        .begin_reauth(account, attempt, false, now)
        .await
        .unwrap();
    assert!(matches!(
        pool.dispatch_lease(id).await,
        Err(PoolError::Reauthenticating(_))
    ));
    assert_eq!(cli.calls.load(Ordering::SeqCst), 1);
    pool.store
        .finish_reauth(account, attempt, ReauthResult::Valid, now)
        .await
        .unwrap();
    assert_eq!(
        pool.dispatch_lease(id).await.unwrap().revision,
        revision + 2
    );
    assert_eq!(cli.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        id
    );
    assert_eq!(cli.calls.load(Ordering::SeqCst), 4);
    assert_eq!(
        pool.dispatch_lease(id).await.unwrap().revision,
        revision + 2
    );
    assert_eq!(cli.calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn failed_status_probe_reports_unavailable_and_is_never_cached() {
    let cli = Arc::new(ProfileProbes {
        response: StatusResponse::Failed,
        ..Default::default()
    });
    let (_root, pool, [id, _]) = enrolled_profiles(test_clock(), cli.clone()).await;
    for expected in 1..=2 {
        assert!(matches!(
            pool.dispatch_lease(id).await,
            Err(PoolError::Unavailable)
        ));
        assert_eq!(cli.calls.load(Ordering::SeqCst), expected);
    }
}

#[tokio::test]
async fn status_timeout_reports_unavailable() {
    let clock = test_clock();
    let cli = Arc::new(ProfileProbes {
        response: StatusResponse::Stalled,
        ..Default::default()
    });
    let (_root, pool, [id, _]) = enrolled_profiles(clock.clone(), cli.clone()).await;
    let probe = pool.dispatch_lease(id);
    let advance = async {
        cli.entered.notified().await;
        clock.advance(super::PROBE_LIMIT).unwrap();
    };
    let (result, ()) = tokio::join!(probe, advance);
    assert!(matches!(result, Err(PoolError::Unavailable)));
}

#[tokio::test]
async fn missing_or_wrong_principal_requires_original_sign_in() {
    for response in [
        StatusResponse::SignedOut,
        StatusResponse::Principal("different"),
        StatusResponse::Principal(""),
        StatusResponse::Principal("two words"),
    ] {
        let (_root, pool, [id, _]) = enrolled_profiles(
            test_clock(),
            Arc::new(ProfileProbes {
                response,
                ..Default::default()
            }),
        )
        .await;
        assert!(
            matches!(pool.dispatch_lease(id).await,Err(PoolError::Authentication(label)) if label=="first")
        );
    }
}

#[tokio::test]
async fn last_current_runtime_retires_endpoint_and_selection_excludes_dead_profile() {
    let (_root, pool, [first, second]) =
        enrolled_profiles(test_clock(), Arc::new(ProfileProbes::default())).await;
    assert!(
        matches!(
            pool.select_and_reserve(ModelFamily::Gemini).await,
            Err(PoolError::NoEligible(reasons)) if reasons == "second (RuntimeUnavailable), first (RuntimeUnavailable)"
        ),
        "enrollment without bound runtimes must not admit create"
    );
    let retired = pool.wait_endpoint_retired();
    tokio::pin!(retired);
    let a = DoorEpoch(1);
    let b = DoorEpoch(2);
    for (id, epoch) in [(first, a), (second, b)] {
        pool.record_boot_state(id, AccountSlotMachine::live_at_boot(0, epoch, 0))
            .unwrap();
    }
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        first
    );
    assert!(
        pool.transition_slot(first, AccountSlotEvent::ProcessExited { door_epoch: a })
            .is_ok()
    );
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        second
    );
    assert!(
        pool.transition_slot(second, AccountSlotEvent::ProcessExited { door_epoch: b })
            .is_ok()
    );
    assert!(futures_util::poll!(retired.as_mut()).is_ready());
    assert!(pool.wait_endpoint_retired().now_or_never().is_some());
    assert_eq!(
        pool.transition_slot(
            first,
            AccountSlotEvent::DispatchRequested {
                revision: 1,
                next_door_epoch: DoorEpoch(3),
                endpoint_retired: false,
            }
        ),
        Err(TransitionError::Domain(AccountSlotRefusal::EndpointRetired))
    );
    assert!(matches!(
        pool.select_and_reserve(ModelFamily::Gemini).await,
        Err(PoolError::EndpointRetired)
    ));
}

#[tokio::test]
async fn stale_exit_cannot_retire_a_pending_or_replaced_runtime_but_failed_replacement_can() {
    let (_root, pool, [first, second]) =
        enrolled_profiles(test_clock(), Arc::new(ProfileProbes::default())).await;
    let retired = pool.wait_endpoint_retired();
    tokio::pin!(retired);
    let original = DoorEpoch(1);
    let peer = DoorEpoch(2);
    for (id, epoch) in [(first, original), (second, peer)] {
        pool.record_boot_state(id, AccountSlotMachine::live_at_boot(0, epoch, 0))
            .unwrap();
    }
    let exit =
        |id, door_epoch| pool.transition_slot(id, AccountSlotEvent::ProcessExited { door_epoch });
    let dispatch = |revision, next_door_epoch| {
        pool.transition_slot(
            first,
            AccountSlotEvent::DispatchRequested {
                revision,
                next_door_epoch,
                endpoint_retired: false,
            },
        )
    };
    assert!(exit(second, peer).is_ok());
    let replacement = DoorEpoch(3);
    assert_eq!(
        dispatch(1, replacement).unwrap(),
        [
            AccountSlotEffect::RetireDoor {
                door_epoch: original
            },
            AccountSlotEffect::StartReplacement {
                target_revision: 1,
                next_door_epoch: replacement
            },
        ]
    );
    assert_eq!(exit(first, original), Err(TransitionError::Stale));
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    assert!(
        pool.transition_slot(
            first,
            AccountSlotEvent::ReplacementSucceeded {
                door_epoch: replacement,
                attachment_generation: 0,
            }
        )
        .is_ok()
    );
    assert_eq!(exit(first, original), Err(TransitionError::Stale));
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        first
    );
    let failed = DoorEpoch(4);
    assert!(dispatch(2, failed).is_ok());
    assert_eq!(exit(first, replacement), Err(TransitionError::Stale));
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    assert!(
        pool.transition_slot(
            first,
            AccountSlotEvent::ReplacementFailed { door_epoch: failed }
        )
        .is_ok()
    );
    assert!(futures_util::poll!(retired.as_mut()).is_ready());
    assert!(pool.wait_endpoint_retired().now_or_never().is_some());
}

#[tokio::test]
async fn panicked_starter_retires_only_its_slot_and_shutdown_drains_live_doors() {
    let clock = test_clock();
    let (root, pool, [first, second]) =
        enrolled_profiles(clock.clone(), Arc::new(ProfileProbes::default())).await;
    let (retired, mut retired_events) = tokio::sync::mpsc::unbounded_channel();
    let table = Arc::new(AccountSlotTable::new(
        pool.clone(),
        (),
        |(), _| {},
        move |door| {
            let retired = retired.clone();
            async move { retired.send(door).unwrap() }
        },
    ));
    table.install_boot(first, 0, Arc::new(first)).unwrap();
    table.install_boot(second, 0, Arc::new(second)).unwrap();
    let account = AntigravityAccountId::try_from(first).unwrap();
    let now = clock.utc_now();
    let attempt = new_identity(now).unwrap();
    let exclusive = super::profile_lock::lock_file(root.path(), first).unwrap();
    fs2::FileExt::try_lock_exclusive(&exclusive).unwrap();
    pool.store
        .begin_reauth(account, attempt, false, now)
        .await
        .unwrap();
    pool.store
        .finish_reauth(account, attempt, ReauthResult::Valid, now)
        .await
        .unwrap();
    drop(exclusive);

    let lease = pool.dispatch_lease(first).await.unwrap();
    let result = table
        .ensure_door_for_revision(first, &lease, |_| async {
            panic!("starter panicked");
        })
        .await;
    assert!(matches!(result, Err(PoolError::Unavailable)));
    assert!(pool.runtime_retired(first));
    assert!(!pool.is_endpoint_retired());
    assert!(table.get(first).is_none());
    assert_eq!(retired_events.try_recv().unwrap().as_ref(), &first);
    assert_eq!(table.live_doors(), vec![Arc::new(second)]);

    table.shutdown().await;
    assert!(table.live_doors().is_empty());
    assert!(pool.is_endpoint_retired());
    assert_eq!(retired_events.try_recv().unwrap().as_ref(), &second);
    assert!(retired_events.try_recv().is_err());
}

async fn waiting_create(
    pool: &Arc<AntigravityAccountPool>,
    clock: &ManualClock,
    budget: Duration,
) -> tokio::task::JoinHandle<Result<super::AccountReservationGuard, PoolError>> {
    let deadline = clock.monotonic_now() + budget;
    let mut waiter = tokio::spawn({
        let pool = pool.clone();
        async move {
            pool.select_and_reserve_waiting(ModelFamily::Gemini, budget)
                .await
        }
    });
    tokio::select! {
        _ = &mut waiter => panic!("create returned before a reservation was released"),
        () = clock.not_due_check_now(deadline) => {}
    }
    waiter
}

#[tokio::test]
async fn waiting_create_acquires_the_released_account_on_commit_or_rollback() {
    for committed in [false, true] {
        let clock = test_clock();
        let cli = Arc::new(ProfileProbes::default());
        let (_root, pool, ids) = enrolled_profiles(clock.clone(), cli.clone()).await;
        bind_profiles(&pool, ids);
        let _other = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
        let held = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
        let released = held.id();
        held.record_pin("pending".into()).unwrap();
        cli.calls.store(0, Ordering::SeqCst);
        cli.usage_calls.store(0, Ordering::SeqCst);
        let waiter = waiting_create(&pool, &clock, Duration::from_secs(15)).await;
        assert_eq!(cli.calls.load(Ordering::SeqCst), 0);
        assert_eq!(cli.usage_calls.load(Ordering::SeqCst), 0);
        if committed {
            held.commit_to_live_session();
        }
        drop(held);
        let next = waiter.await.unwrap().unwrap();
        assert_eq!(next.id(), released);
        assert_eq!(pool.pin("pending").ok(), committed.then_some(released));
    }
}

#[tokio::test]
async fn waiting_create_returns_busy_at_its_deadline() {
    let clock = test_clock();
    let (_root, pool, ids) =
        enrolled_profiles(clock.clone(), Arc::new(ProfileProbes::default())).await;
    bind_profiles(&pool, ids);
    let _first = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    let _second = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    let budget = Duration::from_secs(5);
    let waiter = waiting_create(&pool, &clock, budget).await;
    clock.advance(budget).unwrap();
    assert!(matches!(waiter.await.unwrap(), Err(PoolError::Busy)));
}

#[tokio::test]
async fn endpoint_retirement_wakes_a_waiting_create_with_guards_still_held() {
    let clock = test_clock();
    let (_root, pool, ids) =
        enrolled_profiles(clock.clone(), Arc::new(ProfileProbes::default())).await;
    bind_profiles(&pool, ids);
    let _first = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    let _second = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    let waiter = waiting_create(&pool, &clock, Duration::from_secs(15)).await;
    for (id, door_epoch) in ids.into_iter().zip([DoorEpoch(1), DoorEpoch(2)]) {
        pool.transition_slot(id, AccountSlotEvent::ProcessExited { door_epoch })
            .unwrap();
    }
    assert!(matches!(
        waiter.await.unwrap(),
        Err(PoolError::EndpointRetired)
    ));
}
