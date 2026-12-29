use super::{
    BoxFuture, CancellationToken, InterruptedTurnCandidate, ProviderIdentity,
    RestartCandidateState, RestartRecoveryPrompt, RestartResumePort, SessionDesiredState,
    SessionRef, recovery_task,
};
use collaboration_protocol::EndpointRef;
use std::sync::{Arc, Mutex};

const SESSION: &str = "019f0000-0000-7000-8000-000000000002";

fn turns() -> Vec<InterruptedTurnCandidate> {
    [2, 1]
        .into_iter()
        .map(|started_at_ms| InterruptedTurnCandidate {
            session_key: if started_at_ms == 2 {
                "hub-key".to_owned()
            } else {
                SESSION.to_owned()
            },
            hub_session_id: (started_at_ms == 2).then(|| SESSION.to_owned()),
            turn_id: format!("turn-{started_at_ms}"),
            agent_turn_id: None,
            started_at_ms,
        })
        .collect()
}

fn human_session() -> RestartCandidateState {
    let human = ProviderIdentity::try_human("test-operator".to_owned()).unwrap();
    RestartCandidateState {
        target: SessionRef {
            endpoint: EndpointRef {
                service_id: "019f0000-0000-7000-8000-000000000001"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                endpoint_id: "cursor-local".to_owned().try_into().unwrap(),
            },
            session_id: SESSION.to_owned().try_into().unwrap(),
        },
        created_by: human.clone(),
        approver: human,
        desired_state: SessionDesiredState::Open,
        is_idle: true,
        active_scheduled_run: false,
        is_warm_turn: false,
    }
}

#[derive(Default)]
struct Observed {
    inspected: Mutex<Vec<String>>,
    sent: Mutex<Vec<RestartRecoveryPrompt>>,
}

struct Recovery {
    observed: Arc<Observed>,
    state: Mutex<Option<RestartCandidateState>>,
}

impl Recovery {
    fn new(observed: &Arc<Observed>, state: RestartCandidateState) -> Self {
        Self {
            observed: observed.clone(),
            state: Mutex::new(Some(state)),
        }
    }
}

impl RestartResumePort for Recovery {
    fn inspect_candidate<'a>(
        &'a self,
        turn: &'a InterruptedTurnCandidate,
    ) -> BoxFuture<'a, Option<RestartCandidateState>> {
        self.observed
            .inspected
            .lock()
            .unwrap()
            .push(turn.turn_id.clone());
        Box::pin(std::future::ready(self.state.lock().unwrap().take()))
    }
    fn load_and_prompt_recovery(&self, request: RestartRecoveryPrompt) -> BoxFuture<'_, bool> {
        self.observed.sent.lock().unwrap().push(request);
        Box::pin(std::future::ready(true))
    }
}

#[tokio::test]
async fn newest_turn_of_idle_open_human_session_resumes_once_across_key_forms() {
    let observed = Arc::new(Observed::default());
    let port = Recovery::new(&observed, human_session());
    recovery_task(turns(), port, CancellationToken::new()).await;
    assert_eq!(*observed.inspected.lock().unwrap(), ["turn-2"]);
    let sent = observed.sent.lock().unwrap();
    let [request] = sent.as_slice() else {
        panic!("expected one prompt")
    };
    let expected = human_session();
    assert_eq!(request.target, expected.target);
    assert_eq!(request.requested_by, expected.created_by);
    assert_eq!(request.approver, expected.approver);
    assert_eq!(
        request.text,
        "The Router restarted while your previous turn was running. Check message_inbox and verify what already completed before re-running commands, then resume your interrupted work."
    );
}

#[tokio::test]
async fn delegated_closed_busy_scheduled_and_warm_turns_never_load() {
    let mut delegate = human_session();
    delegate.created_by = ProviderIdentity::Session(delegate.target.clone());
    let mut closed = human_session();
    closed.desired_state = SessionDesiredState::Closed { closed_at_ms: 3 };
    let mut busy = human_session();
    busy.is_idle = false;
    let mut scheduled = human_session();
    scheduled.active_scheduled_run = true;
    let mut warm = human_session();
    warm.is_warm_turn = true;
    for state in [delegate, closed, busy, scheduled, warm] {
        let observed = Arc::new(Observed::default());
        let port = Recovery::new(&observed, state);
        recovery_task(turns(), port, CancellationToken::new()).await;
        assert_eq!(*observed.inspected.lock().unwrap(), ["turn-2"]);
        assert!(observed.sent.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn shutdown_wins_before_the_first_lookup() {
    let observed = Arc::new(Observed::default());
    let port = Recovery::new(&observed, human_session());
    let shutdown = CancellationToken::new();
    shutdown.cancel();
    recovery_task(turns(), port, shutdown).await;
    assert!(observed.inspected.lock().unwrap().is_empty());
    assert!(observed.sent.lock().unwrap().is_empty());
}
