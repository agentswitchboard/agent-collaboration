use super::RuntimeClock;
use super::{
    Arc, BoxFuture, ExternalProviderSupervisor, ManualClock, NativeControlBackend,
    NativeScheduledPromptRunner, Reason, RecordedOutcomes, ReplayHub, ScheduleRunExecutionPort,
    ScheduleRunOutcome, ScheduledLoad, ScheduledPrompt, ScheduledPromptRunner,
    ScheduledSessionBackend, ScheduledSessionReadFailed, ScheduledSubmission, SessionDesiredState,
    SessionId, SessionRef, SessionSnapshot, UnexpectedFallback, UnmaterializedThreadHolder, json,
    schedule_execution_port, start,
};
#[derive(Clone, Copy)]
enum Ownership {
    Absent,
    Busy,
    Gone,
    Ambiguous,
    ReadFailure,
}

struct CandidateStore(Ownership);

impl ScheduledSessionBackend for CandidateStore {
    fn saved_state<'call>(
        &'call self,
        _: &'call str,
    ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn candidates(&self, id: &SessionId) -> Vec<SessionRef> {
        let candidate = |name: &str| {
            let mut endpoint = ExternalProviderSupervisor::schedule_fixture_binding().endpoint;
            endpoint.endpoint_id = name
                .to_owned()
                .try_into()
                .unwrap_or_else(|error| panic!("fixture: {error:?}"));
            SessionRef {
                endpoint,
                session_id: id.clone(),
            }
        };
        let mut targets = vec![candidate("claude-local")];
        if matches!(self.0, Ownership::Ambiguous) {
            targets.push(candidate("cursor-local"));
        }
        targets
    }
    fn snapshot(&self, _: &SessionRef) -> Option<SessionSnapshot> {
        None
    }
    fn recorded<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<bool, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(match self.0 {
            Ownership::ReadFailure => Err(ScheduledSessionReadFailed),
            Ownership::Absent => Ok(false),
            Ownership::Busy | Ownership::Gone | Ownership::Ambiguous => Ok(true),
        }))
    }
    fn load<'a>(&'a self, _: &'a SessionRef) -> BoxFuture<'a, ScheduledLoad> {
        Box::pin(std::future::ready(match self.0 {
            Ownership::Busy => ScheduledLoad::Busy,
            Ownership::Gone => ScheduledLoad::SessionNotFound,
            Ownership::Absent | Ownership::ReadFailure | Ownership::Ambiguous => {
                panic!("no unique owner")
            }
        }))
    }
    fn submit<'a>(
        &'a self,
        _: &'a SessionRef,
        _: ScheduledPrompt,
        _: &'a (dyn Fn() + Send + Sync),
    ) -> BoxFuture<'a, ScheduledSubmission> {
        panic!("no ready target")
    }
}

fn managed(owner: Ownership, clock: Arc<ManualClock>) -> ScheduledPromptRunner {
    ScheduledPromptRunner::new(
        Arc::new(CandidateStore(owner)),
        Arc::new(ReplayHub(std::sync::Mutex::new(None))),
        clock,
    )
}

const THREAD: &str = "01960000-0000-7000-8000-000000000001";

async fn assert_refusal(
    port: Arc<dyn ScheduleRunExecutionPort>,
    clock: &ManualClock,
    reason: Reason,
) {
    let outcomes = RecordedOutcomes::default();
    port.execute(
        start(
            clock.utc_now(),
            "01960000-0000-7000-8000-000000000002",
            THREAD,
            "frozen",
        ),
        &outcomes,
    )
    .await;
    assert!(!outcomes.submission_started());
    assert_eq!(
        *outcomes
            .outcomes
            .lock()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        [ScheduleRunOutcome::StartFailed { reason }]
    );
}

#[tokio::test]
async fn managed_refusals_are_final_even_for_native_shaped_ids() {
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    for (owner, reason) in [
        (Ownership::Busy, Reason::SessionBusy),
        (Ownership::Gone, Reason::SessionGone),
        (Ownership::Ambiguous, Reason::SessionGone),
        (Ownership::ReadFailure, Reason::InternalFault),
    ] {
        let port = schedule_execution_port(Some(managed(owner, clock.clone())), UnexpectedFallback);
        assert_refusal(port, &clock, reason).await;
    }
}

#[tokio::test]
async fn absent_managed_owner_or_supervisor_reaches_native_admission() {
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let backend = NativeControlBackend {
        account: None,
        endpoint: serde_json::from_value(
            json!({"serviceId":"01960000-0000-7000-8000-000000000003","endpointId":"codex-local"}),
        )
        .unwrap(),
        gate: Default::default(),
        codex_home: Default::default(),
    };
    // Only native admission can produce InternalFault here. Exhausted tiers would report Gone.
    for owner in [None, Some(managed(Ownership::Absent, clock.clone()))] {
        let native = NativeScheduledPromptRunner::new(
            backend.clone(),
            Arc::new(UnmaterializedThreadHolder::new()),
            clock.clone(),
        );
        assert_refusal(
            schedule_execution_port(owner, native),
            &clock,
            Reason::InternalFault,
        )
        .await;
    }
}
