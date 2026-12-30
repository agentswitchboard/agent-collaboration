//! A session that changes model while a Central lookup for its previous model
//! is still out: that lookup's answer is discarded, and only the policy for
//! the model it runs now decides whether it is warmed.
use super::*;
use provider_session_machines::session_owner::ObservedSetting;
use tokio::sync::Semaphore;

const SESSION: &str = "session-switching-model";
const MODEL_A: &str = "model-a";
const MODEL_B: &str = "model-b";
const POLL: Duration = Duration::from_secs(5 * 60);

/// Central's answers: model A is warmed every 15 minutes, but each answer for
/// it waits for a released permit; model B is disabled and answered at once.
struct ModelGatedResolver {
    asked: StdMutex<Vec<Option<String>>>,
    model_a_answers: Semaphore,
}

impl ModelGatedResolver {
    fn answering_model_a(times: usize) -> Arc<Self> {
        Arc::new(Self {
            asked: StdMutex::new(Vec::new()),
            model_a_answers: Semaphore::new(times),
        })
    }

    fn asked(&self) -> Vec<Option<String>> {
        lock(&self.asked).clone()
    }
}

impl WarmPolicyResolver for ModelGatedResolver {
    fn resolve_policy<'a>(
        &'a self,
        _target: SessionRef,
        _harness: WarmHarness,
        confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        let model = confirmed_model.map(|model| model.0);
        lock(&self.asked).push(model.clone());
        Box::pin(async move {
            let cadence = if model.as_deref() == Some(MODEL_A) {
                let Ok(answer) = self.model_a_answers.acquire().await else {
                    return WarmPolicyLookup::Unavailable { scope: None };
                };
                answer.forget();
                Some(cadence(15, 1))
            } else {
                None
            };
            WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
                cadence,
                scope: None,
            })
        })
    }
}

fn confirm_model(harness: &Harness, model: &str) {
    harness.warm.observe_session_settings(
        SESSION,
        fixture_run(),
        &BTreeMap::from([(
            ProviderSettingKind::Model,
            SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId(model.to_owned())),
                cause: None,
            },
        )]),
    );
}

fn asked(models: &[&str]) -> Vec<Option<String>> {
    models
        .iter()
        .map(|model| Some((*model).to_owned()))
        .collect()
}

#[tokio::test]
async fn a_turn_end_lookup_for_the_previous_model_is_discarded_after_a_model_change() {
    // Arrange: model A's lookup goes out when the turn ends and is held there.
    let resolver = ModelGatedResolver::answering_model_a(0);
    let mut harness = managed_harness(WarmHarness::Cursor, None, resolver.clone());
    confirm_model(&harness, MODEL_A);
    harness.real_turn(SESSION, "turn-1");
    harness.settle().await;
    assert_eq!(resolver.asked(), asked(&[MODEL_A]));

    // Act: the owner confirms model B, then A's enabled answer arrives.
    confirm_model(&harness, MODEL_B);
    harness.settle().await;
    resolver.model_a_answers.add_permits(1);
    harness.settle().await;
    for _ in 0..12 {
        harness.advance(POLL).await;
    }

    // Assert: A's 15-minute answer warmed nothing; every later lookup asked for B.
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 0);
    let later = resolver.asked().split_off(1);
    assert!(!later.is_empty(), "the change resolves again for model B");
    assert!(
        later.iter().all(|model| model.as_deref() == Some(MODEL_B)),
        "{later:?}"
    );
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn a_model_change_disarms_the_cached_deadline_before_fire() {
    let resolver = ModelGatedResolver::answering_model_a(1);
    let mut harness = managed_harness(WarmHarness::Cursor, None, resolver.clone());
    confirm_model(&harness, MODEL_A);
    harness.real_turn(SESSION, "turn-1");
    harness.settle().await;
    for _ in 0..2 {
        harness.advance(POLL).await;
    }
    assert_eq!(
        resolver.asked(),
        asked(&[MODEL_A]),
        "cached policy remains armed without another lookup"
    );

    // Act: the owner confirms model B, invalidating A's cached answer.
    confirm_model(&harness, MODEL_B);
    harness.settle().await;
    harness.settle().await;
    for _ in 0..12 {
        harness.advance(POLL).await;
    }

    // Assert: no warm prompt, and only model B is asked about from then on.
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 0);
    let later = resolver.asked().split_off(1);
    assert!(!later.is_empty(), "the change resolves again for model B");
    assert!(
        later.iter().all(|model| model.as_deref() == Some(MODEL_B)),
        "{later:?}"
    );
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn fallback_timer_rechecks_the_model_before_submitting() {
    let resolver = ScriptedPolicyResolver::new(None);
    let harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    confirm_model(&harness, MODEL_A);
    harness.real_turn(SESSION, "first");
    harness.settle().await;
    for seconds in [5, 30] {
        harness.advance(Duration::from_secs(seconds)).await;
    }
    assert!(
        lock(&lock(&harness.warm.inner.sessions).sessions[SESSION])
            .timer_task
            .is_some()
    );

    // Change only the ledger so cancellation cannot mask a missing check at fire time.
    assert!(harness.warm.session_models().record_for_run(
        &endpoint(),
        SESSION,
        fixture_run(),
        Some(SettingValueId(MODEL_B.to_owned())),
    ));
    harness.advance(Duration::from_secs(55 * 60)).await;
    assert_eq!(harness.attempts(), 0);
    assert_eq!(resolver.calls().len(), 3);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn offline_model_change_cannot_reuse_a_confirmed_cadence_or_fallback() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    let harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    confirm_model(&harness, MODEL_A);
    harness.real_turn(SESSION, "turn-1");
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 1);

    resolver.set(None);
    confirm_model(&harness, MODEL_B);
    harness.settle().await;
    for seconds in [5, 30, 4 * 60, 55 * 60] {
        harness.advance(Duration::from_secs(seconds)).await;
        assert_eq!(harness.attempts(), 0);
    }
    assert_eq!(resolver.calls().len(), 4);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn the_same_model_confirmed_again_keeps_its_armed_warm_prompt() {
    // Arrange: model A is answered every time.
    let resolver = ModelGatedResolver::answering_model_a(64);
    let mut harness = managed_harness(WarmHarness::Cursor, None, resolver.clone());
    confirm_model(&harness, MODEL_A);
    harness.real_turn(SESSION, "turn-1");
    harness.settle().await;

    // Act: an unrelated settings snapshot confirms the same model before the prompt is due.
    harness.advance(POLL).await;
    confirm_model(&harness, MODEL_A);
    harness.settle().await;
    harness.advance(POLL).await;
    harness.advance(POLL).await;

    // Assert: the 15-minute warm prompt still goes out for model A.
    assert!(harness.next_sent().is_some(), "{:?}", resolver.asked());
    assert!(
        resolver
            .asked()
            .iter()
            .all(|model| model.as_deref() == Some(MODEL_A))
    );
    harness.warm.shutdown().await;
}
