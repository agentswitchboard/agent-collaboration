use super::OwnerApprovalBindings;
use crate::{ApprovalCustodyError, ConnectionApprovalScopeHandle, observe_cancellation};
use session_event_model::{
    ApprovalChoice, ApprovalEffect, ApprovalRequest, ApprovalScope, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionsOrigin, QuestionRequest, QuestionResponse,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use switchboard_harness_contracts::{
    ApprovalContext, ApprovalPortOutcome, Decision, ExactTurn, OwnerIncarnation,
    RequestCancellation, RequestCancellationSignal, RequestFuture, RequestPolicy,
    SessionGeneration, StopRequestsCause, TransportRun, TurnId,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type StubPayloads = (
    Option<ExactTurn>,
    u64,
    ApprovalRequest,
    QuestionRequest,
    QuestionResponse,
    ManagedInteractionRefusal,
);

#[derive(Default)]
struct StubPolicy {
    decide_calls: AtomicUsize,
    gate: Notify,
    stop_causes: Mutex<Vec<StopRequestsCause>>,
}

impl RequestPolicy<StubPayloads> for StubPolicy {
    fn decide_approval(
        &self,
        _context: ApprovalContext<Option<ExactTurn>>,
        _request: ApprovalRequest,
        cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        self.decide_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::select! {
                () = self.gate.notified() => Decision::Answer(ApprovalPortOutcome::Cancelled),
                () = cancellation.request.cancelled() => Decision::Answer(ApprovalPortOutcome::Cancelled),
            }
        })
    }

    fn decide_question(
        &self,
        _context: ApprovalContext<Option<ExactTurn>>,
        _request: QuestionRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
    }

    fn operation_id(&self, _context: &Option<ExactTurn>) -> u64 {
        1
    }

    fn binding_retirement(
        &self,
        _context: &Option<ExactTurn>,
    ) -> Arc<dyn RequestCancellationSignal> {
        observe_cancellation(CancellationToken::new())
    }

    fn bind_owner_scope(&self, context: &mut Option<ExactTurn>, turn: ExactTurn) {
        *context = Some(turn);
    }

    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        None
    }

    fn cancel_after_managed_refusal(
        &self,
        _context: ApprovalContext<Option<ExactTurn>>,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }

    fn stop_all(
        &self,
        _context: Option<ExactTurn>,
        _turn: ExactTurn,
        cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        self.stop_causes
            .lock()
            .expect("stop causes lock")
            .push(cause);
        Box::pin(async {})
    }
}

#[derive(Clone, Default)]
struct StubScopeHandle {
    connection_lost: Arc<AtomicUsize>,
    session_closed: Arc<AtomicUsize>,
}

impl ConnectionApprovalScopeHandle for StubScopeHandle {
    fn emit_session_closed(
        &self,
        _session: &str,
        _incarnation: Option<OwnerIncarnation>,
        _generation: Option<SessionGeneration>,
    ) {
        self.session_closed.fetch_add(1, Ordering::SeqCst);
    }

    fn emit_connection_lost(&self) {
        self.connection_lost.fetch_add(1, Ordering::SeqCst);
    }

    fn emit_reply_handle_unavailable_for_run(
        &self,
        _session: &str,
        _incarnation: OwnerIncarnation,
        _generation: SessionGeneration,
    ) {
    }

    fn emit_turn_stopped(
        &self,
        _session: &str,
        _incarnation: OwnerIncarnation,
        _generation: SessionGeneration,
        _turn: TurnId,
    ) {
    }
}

fn sample_run(generation: u64) -> TransportRun {
    TransportRun {
        incarnation: OwnerIncarnation(Uuid::from_u128(0x0198_1f2b_d79c_7abc_8000_0000_0000_0001)),
        generation: SessionGeneration::from_number(generation),
    }
}

fn sample_turn(suffix: u128) -> TurnId {
    TurnId(Uuid::from_u128(
        0x0198_1f2b_d79c_7abc_8000_0000_0000_0100 + suffix,
    ))
}

#[test]
fn install_enforces_single_active_context_and_releases_on_drop() {
    let policy = Arc::new(StubPolicy::default());
    let bindings: OwnerApprovalBindings<StubPayloads, StubScopeHandle> = OwnerApprovalBindings::new(
        Arc::new(Mutex::new(HashMap::new())),
        policy,
        CancellationToken::new(),
    );

    let run = sample_run(1);
    let turn_one = sample_turn(1);
    let lease_one = bindings
        .install("sess-1".into(), run, turn_one, None)
        .expect("initial lease installs");
    let context = bindings
        .active_context("sess-1")
        .expect("installed context is visible");
    assert_eq!(
        context.exact_turn(),
        Some(ExactTurn {
            run,
            turn: turn_one,
        })
    );
    assert!(context.responses.is_open());

    let duplicate = bindings.install("sess-1".into(), run, sample_turn(2), None);
    assert!(matches!(
        duplicate,
        Err(ApprovalCustodyError::AlreadyActive)
    ));

    drop(lease_one);
    assert!(bindings.active_context("sess-1").is_none());
    assert!(!context.responses.is_open());
    assert!(context.cancelling.is_cancelled());

    let turn_two = sample_turn(2);
    let lease_two = bindings
        .install("sess-1".into(), run, turn_two, None)
        .expect("new lease installs after prior lease drops");
    assert_eq!(
        bindings
            .active_context("sess-1")
            .and_then(|active| active.exact_turn()),
        Some(ExactTurn {
            run,
            turn: turn_two,
        })
    );
    drop(lease_two);
}

#[test]
fn stop_connection_and_retirement_reject_new_leases_and_notify_scope() {
    let policy = Arc::new(StubPolicy::default());
    let scope = StubScopeHandle::default();
    let bindings: OwnerApprovalBindings<StubPayloads, StubScopeHandle> = OwnerApprovalBindings::new(
        Arc::new(Mutex::new(HashMap::new())),
        policy,
        CancellationToken::new(),
    );
    bindings.attach_scope(scope.clone());

    let run = sample_run(1);
    let _lease = bindings
        .install("sess-1".into(), run, sample_turn(1), None)
        .expect("lease installs before stop");

    bindings.stop_connection();
    assert!(bindings.active_context("sess-1").is_none());
    assert_eq!(scope.connection_lost.load(Ordering::SeqCst), 1);

    let after_stop = bindings.install("sess-1".into(), run, sample_turn(2), None);
    assert!(matches!(
        after_stop,
        Err(ApprovalCustodyError::ContextUnavailable)
    ));

    let retired = CancellationToken::new();
    retired.cancel();
    let retired_bindings: OwnerApprovalBindings<StubPayloads, StubScopeHandle> =
        OwnerApprovalBindings::new(
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(StubPolicy::default()),
            retired,
        );
    let on_retired = retired_bindings.install("sess-2".into(), run, sample_turn(3), None);
    assert!(matches!(
        on_retired,
        Err(ApprovalCustodyError::ContextUnavailable)
    ));
}

#[tokio::test]
async fn decide_approval_short_circuits_when_closed_and_cancels_on_peer_withdrawal() {
    let policy = Arc::new(StubPolicy::default());
    let policy_handle: Arc<dyn RequestPolicy<StubPayloads>> = policy.clone();
    let bindings: OwnerApprovalBindings<StubPayloads, StubScopeHandle> = OwnerApprovalBindings::new(
        Arc::new(Mutex::new(HashMap::new())),
        policy_handle,
        CancellationToken::new(),
    );
    let run = sample_run(2);
    let lease = bindings
        .install("sess-3".into(), run, sample_turn(4), None)
        .expect("lease installs");
    let context = bindings
        .active_context("sess-3")
        .expect("active context present");

    let peer_token = CancellationToken::new();
    peer_token.cancel();
    let options = OfferedOptions::new(vec![OfferedOption {
        option_id: OfferedOptionId::new("allow-once").expect("valid option id"),
        label: "Allow once".into(),
        choice: ApprovalChoice::new(ApprovalEffect::Allow, ApprovalScope::Once),
    }])
    .expect("valid offered options");
    let request = ApprovalRequest {
        request_id: "req-approve-1".into(),
        title: "Run check".into(),
        description: None,
        subject: None,
        options_origin: OptionsOrigin::AgentOffered,
        options,
    };
    let outcome = context
        .decide_approval(
            policy.as_ref(),
            request.clone(),
            observe_cancellation(peer_token),
        )
        .await;
    assert_eq!(outcome, ApprovalPortOutcome::Cancelled);
    assert_eq!(policy.decide_calls.load(Ordering::SeqCst), 1);

    drop(lease);
    let closed_outcome = context
        .decide_approval(
            policy.as_ref(),
            request,
            observe_cancellation(CancellationToken::new()),
        )
        .await;
    assert_eq!(closed_outcome, ApprovalPortOutcome::Cancelled);
    assert_eq!(
        policy.decide_calls.load(Ordering::SeqCst),
        1,
        "closed barrier must short-circuit without calling policy"
    );
}
