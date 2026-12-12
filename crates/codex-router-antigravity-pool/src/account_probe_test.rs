use super::{
    AntigravityAccountPool, AntigravityCliPort, AsyncSqliteStateStore, EnrolledPrincipal,
    ModelFamily, PoolError, PromptFenceAction, lock,
};
use acp_provider_adapters::antigravity_profile_adapter::{Probe, Usage, UsageBucket};
use codex_router_state::antigravity_accounts::{
    AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome,
};
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        RemoteEffect, RestoreDisposition, RestoreFailure, RestorePhase, RestoreResult, RunAttempt,
        SessionOwnerReply,
    },
};
use router_clock::{ManualClock, RuntimeClock};
use std::{path::Path, sync::Arc};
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
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2026-12-12T00:00:00Z".parse().unwrap()));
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
    let pool = AntigravityAccountPool::open(
        root.path().to_owned(),
        clock,
        Arc::new(ColdProfiles {
            valid_remaining,
            started: Barrier::new(4),
            wrong_usage_ready: Notify::new(),
        }),
    )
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
