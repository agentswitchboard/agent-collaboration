#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{
    Arc, BoxFuture, ProviderOperationEffect, ScheduleRunOutcome, ScheduledLoad, ScheduledPrompt,
    ScheduledPromptOutcomes, ScheduledPromptRunner, ScheduledPromptTierOutcome,
    ScheduledSessionBackend, ScheduledSessionReadFailed, ScheduledSubmission, SessionDesiredState,
    SessionEventHub, SessionEventHubError, SessionId, SessionRef, SessionSnapshot,
    StartFailureReason, SubmissionEvidence, submission_evidence,
};
use crate::scheduled_prompt_outcomes::ScheduledPromptTier;
use collaboration_contracts::{
    HubFuture, HubSessionSummary, SessionEventAttachment, SkillViewAttachment,
};
use session_event_model::SessionState;
use std::{path::PathBuf, sync::Mutex};

struct FixtureBackend {
    targets: Vec<SessionRef>,
    loads: std::sync::atomic::AtomicUsize,
    saved: SessionDesiredState,
    load: ScheduledLoad,
}

impl ScheduledSessionBackend for FixtureBackend {
    fn saved_state<'call>(
        &'call self,
        _: &'call str,
    ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(Ok(Some(self.saved))))
    }

    fn candidates(&self, _: &SessionId) -> Vec<SessionRef> {
        self.targets.clone()
    }

    fn snapshot(&self, _: &SessionRef) -> Option<SessionSnapshot> {
        None
    }

    fn recorded<'call>(
        &'call self,
        _: &'call SessionRef,
    ) -> BoxFuture<'call, Result<bool, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(Ok(true)))
    }

    fn load<'call>(&'call self, _: &'call SessionRef) -> BoxFuture<'call, ScheduledLoad> {
        self.loads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Box::pin(std::future::ready(self.load))
    }

    fn submit<'call>(
        &'call self,
        _: &'call SessionRef,
        _: ScheduledPrompt,
        _: &'call (dyn Fn() + Send + Sync),
    ) -> BoxFuture<'call, ScheduledSubmission> {
        Box::pin(std::future::ready(ScheduledSubmission::Unsent))
    }
}

struct NoHub;

impl SessionEventHub for NoHub {
    fn attach(&self, _: message_board::SessionRef) -> HubFuture<'_, SessionEventAttachment> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }

    fn skill_view(
        &self,
        _: message_board::SessionRef,
        _: PathBuf,
    ) -> HubFuture<'_, SkillViewAttachment> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }

    fn sessions(
        &self,
        _: message_board::SessionEndpointRef,
    ) -> HubFuture<'_, Vec<HubSessionSummary>> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }

    fn state(&self, _: message_board::SessionRef) -> HubFuture<'_, SessionState> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }
}

#[derive(Default)]
struct Reports(Mutex<Vec<ScheduleRunOutcome>>);

impl ScheduledPromptOutcomes for Reports {
    fn report(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, ()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(outcome);
        Box::pin(std::future::ready(()))
    }
}

fn target(endpoint: &str) -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":endpoint},
        "sessionId":"schedule-target"
    }))
    .unwrap_or_else(|error| panic!("fixture: {error:?}"))
}

#[tokio::test]
async fn two_recorded_owners_are_refused_and_an_unsupported_single_owner_is_gone() {
    for candidates in [
        vec![target("first-provider"), target("second-provider")],
        vec![target("first-provider")],
    ] {
        let expect_loads = usize::from(candidates.len() == 1);
        let backend = Arc::new(FixtureBackend {
            targets: candidates,
            loads: 0.into(),
            load: ScheduledLoad::Unsupported,
            saved: SessionDesiredState::Open,
        });
        let runner = ScheduledPromptRunner::new(
            backend.clone(),
            Arc::new(NoHub),
            Arc::new(router_clock::ManualClock::new(
                "2030-01-01T12:00:00Z".parse().unwrap(),
            )),
        );
        let reports = Reports::default();
        runner
            .execute("schedule-target", "scheduled work", &reports)
            .await;
        assert_eq!(
            backend.loads.load(std::sync::atomic::Ordering::Relaxed),
            expect_loads
        );
        assert_eq!(
            *reports.0.lock().unwrap(),
            [ScheduleRunOutcome::StartFailed {
                reason: StartFailureReason::SessionGone
            }]
        );
    }
}

#[tokio::test]
async fn a_saved_closure_refuses_a_schedule_before_provider_load_or_native_fallback() {
    for saved in [
        SessionDesiredState::Closed { closed_at_ms: 10 },
        SessionDesiredState::Archived,
    ] {
        for targets in [vec![target("first-provider")], vec![]] {
            let backend = Arc::new(FixtureBackend {
                targets,
                loads: 0.into(),
                load: ScheduledLoad::Unsupported,
                saved,
            });
            let runner = ScheduledPromptRunner::new(
                backend.clone(),
                Arc::new(NoHub),
                Arc::new(router_clock::ManualClock::new(
                    "2030-01-01T12:00:00Z".parse().unwrap(),
                )),
            );
            let reports = Reports::default();
            assert_eq!(
                runner
                    .try_execute("schedule-target", "frozen", &reports)
                    .await,
                ScheduledPromptTierOutcome::Handled
            );
            assert_eq!(backend.loads.load(std::sync::atomic::Ordering::Relaxed), 0);
            assert_eq!(
                *reports.0.lock().unwrap(),
                [ScheduleRunOutcome::StartFailed {
                    reason: StartFailureReason::SessionBlocked
                }]
            );
        }
    }
}

#[test]
fn submission_that_may_have_crossed_the_provider_boundary_never_authorizes_a_retry() {
    assert_eq!(
        submission_evidence(ScheduledSubmission::Failed(ProviderOperationEffect::None)),
        SubmissionEvidence::Unsent(StartFailureReason::InternalFault)
    );
    assert_eq!(
        submission_evidence(ScheduledSubmission::Busy),
        SubmissionEvidence::Unsent(StartFailureReason::SessionBusy)
    );
    assert_eq!(
        submission_evidence(ScheduledSubmission::Failed(
            ProviderOperationEffect::Unknown
        )),
        SubmissionEvidence::Ambiguous
    );
    assert_eq!(
        submission_evidence(ScheduledSubmission::RecordingBehind),
        SubmissionEvidence::RecordingBehind
    );
    assert_eq!(
        submission_evidence(ScheduledSubmission::ProviderStarted),
        SubmissionEvidence::Started
    );
}

#[tokio::test]
async fn cancellation_during_session_preparation_never_marks_submission_started() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Notify;

    struct HoldingLoadBackend {
        target: SessionRef,
        entered_load: Notify,
    }
    impl ScheduledSessionBackend for HoldingLoadBackend {
        fn saved_state<'call>(
            &'call self,
            _: &'call str,
        ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>>
        {
            Box::pin(std::future::ready(Ok(Some(SessionDesiredState::Open))))
        }

        fn candidates(&self, _: &SessionId) -> Vec<SessionRef> {
            vec![self.target.clone()]
        }
        fn snapshot(&self, _: &SessionRef) -> Option<SessionSnapshot> {
            None
        }
        fn recorded<'call>(
            &'call self,
            _: &'call SessionRef,
        ) -> BoxFuture<'call, Result<bool, ScheduledSessionReadFailed>> {
            Box::pin(std::future::ready(Ok(true)))
        }
        fn load<'call>(&'call self, _: &'call SessionRef) -> BoxFuture<'call, ScheduledLoad> {
            Box::pin(async move {
                self.entered_load.notify_one();
                std::future::pending().await
            })
        }
        fn submit<'call>(
            &'call self,
            _: &'call SessionRef,
            _: ScheduledPrompt,
            on_handoff: &'call (dyn Fn() + Send + Sync),
        ) -> BoxFuture<'call, ScheduledSubmission> {
            on_handoff();
            Box::pin(std::future::ready(ScheduledSubmission::ProviderStarted))
        }
    }

    struct TrackedOutcomes {
        submission_started: AtomicBool,
    }
    impl ScheduledPromptOutcomes for TrackedOutcomes {
        fn mark_submission_started(&self) {
            self.submission_started.store(true, Ordering::SeqCst);
        }
        fn report(&self, _: ScheduleRunOutcome) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }

    let backend = Arc::new(HoldingLoadBackend {
        target: target("first-provider"),
        entered_load: Notify::new(),
    });
    let runner = Arc::new(ScheduledPromptRunner::new(
        backend.clone(),
        Arc::new(NoHub),
        Arc::new(router_clock::ManualClock::new(
            "2030-01-01T12:00:00Z".parse().unwrap(),
        )),
    ));
    let outcomes = Arc::new(TrackedOutcomes {
        submission_started: AtomicBool::new(false),
    });
    let task = tokio::spawn({
        let runner = Arc::clone(&runner);
        let outcomes = Arc::clone(&outcomes);
        async move {
            runner
                .execute("schedule-target", "scheduled work", outcomes.as_ref())
                .await;
        }
    });

    backend.entered_load.notified().await;
    task.abort();
    let _ = task.await;
    assert!(
        !outcomes.submission_started.load(Ordering::SeqCst),
        "cancellation during session load preparation must never mark submission started"
    );
}

#[tokio::test]
async fn missing_ready_snapshot_is_a_fault_and_busy_load_is_contention() {
    for (load, reason) in [
        (ScheduledLoad::Ready, StartFailureReason::InternalFault),
        (ScheduledLoad::Busy, StartFailureReason::SessionBusy),
        (
            ScheduledLoad::InternalFault,
            StartFailureReason::InternalFault,
        ),
    ] {
        let runner = ScheduledPromptRunner::new(
            Arc::new(FixtureBackend {
                targets: vec![target("first-provider")],
                loads: 0.into(),
                saved: SessionDesiredState::Open,
                load,
            }),
            Arc::new(NoHub),
            Arc::new(router_clock::ManualClock::new(
                "2030-01-01T12:00:00Z".parse().unwrap(),
            )),
        );
        let reports = Reports::default();
        runner
            .execute("schedule-target", "scheduled work", &reports)
            .await;
        assert_eq!(
            *reports.0.lock().unwrap(),
            [ScheduleRunOutcome::StartFailed { reason }]
        );
    }
}
