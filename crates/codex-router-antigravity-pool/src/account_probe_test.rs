use super::{
    AntigravityAccountPool, AntigravityCliPort, AsyncSqliteStateStore, EnrolledPrincipal,
    ModelFamily, PoolError, PromptFenceAction, lock,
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
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{Barrier, Notify};
use uuid::Uuid;

struct ColdProfiles {
    valid_remaining: f64,
    started: Barrier,
    wrong_usage_ready: Notify,
}
impl AntigravityCliPort for ColdProfiles {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            self.started.wait().await;
            if home.ends_with("first") {
                self.wrong_usage_ready.notified().await;
                Ok(Some("different".into()))
            } else {
                Ok(Some("second".into()))
            }
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move {
            self.started.wait().await;
            let wrong = home.ends_with("first");
            if wrong {
                self.wrong_usage_ready.notify_one();
            }
            Ok(Usage {
                gemini: Some(vec![UsageBucket {
                    id: "gemini-weekly".into(),
                    window: "weekly".into(),
                    remaining_fraction: if wrong { 1.0 } else { self.valid_remaining },
                    reset_time: None,
                    disabled: false,
                }]),
                third_party: None,
            })
        })
    }
}

async fn profiles(
    valid_remaining: f64,
) -> (tempfile::TempDir, Arc<AntigravityAccountPool>, [Uuid; 2]) {
    enrolled_profiles(
        test_clock(),
        Arc::new(ColdProfiles {
            valid_remaining,
            started: Barrier::new(4),
            wrong_usage_ready: Notify::new(),
        }),
    )
    .await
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
    let (_root, pool, [id, _]) = enrolled_profiles(clock.clone(), cli.clone()).await;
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
    let retired = pool.wait_endpoint_retired();
    tokio::pin!(retired);
    let a = pool.register_live_runtime(first);
    let b = pool.register_live_runtime(second);
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        first
    );
    assert!(pool.retire_runtime_if_current(first, a));
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        second
    );
    assert!(pool.retire_runtime_if_current(second, b));
    assert!(futures_util::poll!(retired.as_mut()).is_ready());
    assert!(pool.wait_endpoint_retired().now_or_never().is_some());
    let Err(PoolError::NoEligible(reasons)) = pool.select_and_reserve(ModelFamily::Gemini).await
    else {
        panic!("no runtime should be available")
    };
    assert_eq!(
        reasons,
        "second (RuntimeUnavailable), first (RuntimeUnavailable)"
    );
}

#[tokio::test]
async fn stale_exit_cannot_retire_a_pending_or_replaced_runtime_but_failed_replacement_can() {
    let (_root, pool, [first, second]) =
        enrolled_profiles(test_clock(), Arc::new(ProfileProbes::default())).await;
    let retired = pool.wait_endpoint_retired();
    tokio::pin!(retired);
    let original = pool.register_live_runtime(first);
    let peer = pool.register_live_runtime(second);
    assert!(pool.retire_runtime_if_current(second, peer));
    let pending = pool.begin_runtime_replacement(first);
    assert!(!pool.retire_runtime_if_current(first, original));
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    let replacement = pool.register_live_runtime(first);
    assert!(!pool.retire_runtime_if_current(first, pending));
    assert!(!pool.retire_runtime_if_current(first, original));
    assert_eq!(
        pool.select_and_reserve(ModelFamily::Gemini)
            .await
            .unwrap()
            .id(),
        first
    );
    let failed = pool.begin_runtime_replacement(first);
    assert!(!pool.retire_runtime_if_current(first, replacement));
    assert!(futures_util::poll!(retired.as_mut()).is_pending());
    assert!(pool.retire_runtime_if_current(first, failed));
    assert!(futures_util::poll!(retired.as_mut()).is_ready());
    assert!(pool.wait_endpoint_retired().now_or_never().is_some());
}
