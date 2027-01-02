#![forbid(unsafe_code)]
//! Notice and wake handover to a Codex app-server thread, against a scripted route that
//! answers with the typed results the real route emits. The real route's own handling of
//! Host text is proved against a native socket in collaboration-service.

use super::*;
use collaboration_contracts::{DeliveryContractError, NativeRefusalCode, UnsentCause};
use router_clock::ClockNow as _;
use std::{sync::Mutex, time::Duration};

use collaboration_protocol::DeliveryClientReceipt;

use crate::push_delivery_test_support::{
    MACHINE, OTHER_MACHINE, SESSION, claimed_notice, mail_target, manual_clock, wake_request,
};

/// A recorded Host-text write: the thread, the words and the native mode.
type RecordedWrite = (String, String, NativeMessageDelivery);

struct ScriptedCodexRoute {
    gate: ResumeGate,
    presence: RoutePresence,
    answer: fn() -> Result<NativeDeliveryResult, DeliveryContractError>,
    writes: Mutex<Vec<RecordedWrite>>,
}

impl ScriptedCodexRoute {
    fn new(
        presence: RoutePresence,
        answer: fn() -> Result<NativeDeliveryResult, DeliveryContractError>,
    ) -> Arc<Self> {
        Arc::new(Self {
            gate: ResumeGate::Allow,
            presence,
            answer,
            writes: Mutex::new(Vec::new()),
        })
    }

    fn running(answer: fn() -> Result<NativeDeliveryResult, DeliveryContractError>) -> Arc<Self> {
        Self::new(RoutePresence::Running, answer)
    }

    fn writes(&self) -> Vec<RecordedWrite> {
        self.writes.lock().expect("writes lock").clone()
    }
}

impl CodexHostTextRoute for ScriptedCodexRoute {
    fn before_resume<'a>(
        &'a self,
        _: &'a MailSessionRef,
        _: &'a SessionRef,
        _: DeliveryKind,
    ) -> futures_util::future::BoxFuture<'a, ResumeGate> {
        Box::pin(std::future::ready(self.gate))
    }
    fn presence<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> DeliveryFuture<'call, RoutePresence> {
        assert_eq!(target, &codex_target());
        let presence = self.presence.clone();
        Box::pin(async move { Ok(presence) })
    }

    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult> {
        self.writes.lock().expect("writes lock").push((
            String::from(text.target.session_id),
            text.text.as_str().to_owned(),
            text.mode,
        ));
        let answer = (self.answer)();
        Box::pin(async move { answer })
    }
}

fn codex_endpoint() -> EndpointRef {
    serde_json::from_value(serde_json::json!({
        "serviceId": "00000000-0000-4000-8000-000000000001",
        "endpointId": "codex-local"
    }))
    .expect("codex endpoint")
}

fn codex_target() -> SessionRef {
    SessionRef {
        endpoint: codex_endpoint(),
        session_id: SessionId::try_from(SESSION.to_owned()).expect("thread id"),
    }
}

fn observed(outcome: collaboration_contracts::NativeObservedOutcome) -> NativeDeliveryResult {
    NativeDeliveryResult::observed(
        outcome,
        Some(collaboration_protocol::SessionReachability::CodexAppServer),
        None::<DeliveryClientReceipt>,
    )
}

fn turn_started() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(observed(
        collaboration_contracts::NativeObservedOutcome::Started,
    ))
}

fn turn_steered() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(observed(
        collaboration_contracts::NativeObservedOutcome::Steered,
    ))
}

fn outcome_unknown() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(NativeDeliveryResult::unknown())
}

fn transport_failed() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Err(DeliveryContractError::ClientOperation)
}

fn no_active_turn() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(NativeDeliveryResult::not_submitted(
        "noActiveTurn",
        false,
        UnsentCause::Refused(NativeRefusalCode::NoActiveTurn),
    ))
}

fn backend_unavailable() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(NativeDeliveryResult::not_submitted(
        "Native backend unavailable",
        true,
        UnsentCause::Holdable {
            otherwise: NativeRefusalCode::NativeUnavailable,
        },
    ))
}

/// A proved non-write on the steer path, shaped as the real route emits it for a host-text
/// steer (collaboration-service `message_delivery_paths`).
fn steer_path_rejection(operation: &str, cause: &str, submission: &str) -> NativeDeliveryResult {
    let rejection: collaboration_protocol::DeliveryRejection =
        serde_json::from_value(serde_json::json!({
            "reason": "unknown",
            "nextAction": "retryLater",
            "clientCode": null,
            "detail": null,
            "nativeFailure": {
                "operation": operation,
                "stage": "steer",
                "cause": cause,
                "generation": {
                    "serviceEpoch": "00000000-0000-4000-8000-000000000001",
                    "generation": 1
                },
                "resume": "notRequested",
                "submission": submission
            }
        }))
        .expect("native rejection");
    NativeDeliveryResult::rejected(
        rejection,
        UnsentCause::for_rejection(collaboration_protocol::DeliveryRejectionReason::Unknown),
    )
}

/// Codex answered `turn/steer` with a JSON-RPC rejection.
fn steer_rejected() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(steer_path_rejection(
        "turn/steer",
        "nativeRejected",
        "rejected",
    ))
}

/// `thread/turns/list` showed the active turn had already ended, so no steer was sent.
fn active_turn_gone() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(steer_path_rejection(
        "thread/turns/list",
        "missingActiveTurn",
        "notDispatched",
    ))
}

/// The steer request could not be sent at all; this is not a refusal.
fn steer_request_unavailable() -> Result<NativeDeliveryResult, DeliveryContractError> {
    Ok(steer_path_rejection(
        "turn/steer",
        "nativeRequestUnavailable",
        "notDispatched",
    ))
}

fn notice_adapter(
    route: Arc<ScriptedCodexRoute>,
    clock: Arc<router_clock::ManualClock>,
) -> CodexAppServerNoticeAdapter {
    CodexAppServerNoticeAdapter::new(
        route,
        codex_endpoint(),
        MACHINE.parse().expect("machine"),
        clock,
    )
}

async fn notice_outcome(route: Arc<ScriptedCodexRoute>) -> NoticeWriteOutcome {
    let clock = manual_clock();
    let adapter = notice_adapter(route, clock.clone());
    let target = mail_target(MACHINE);
    let (notice, _authority) = claimed_notice(&clock, target.clone());
    let Ok(run) = adapter.ready(&target).await else {
        panic!("a running thread yields a run");
    };
    run.offer(notice).await
}

#[tokio::test]
async fn a_notice_starts_an_idle_thread_or_steers_an_active_one_as_one_auto_write() {
    let taken_at = manual_clock().utc_now();
    for answer in [turn_started, turn_steered] {
        // Arrange
        let route = ScriptedCodexRoute::running(answer);
        // Act
        let outcome = notice_outcome(route.clone()).await;
        // Assert: the notice words reached the exact thread once, as an Auto write.
        assert_eq!(outcome, NoticeWriteOutcome::Written { taken_at });
        assert_eq!(
            route.writes(),
            vec![(
                SESSION.to_owned(),
                "You have 1 new message. Read them with message_inbox.".to_owned(),
                NativeMessageDelivery::Auto,
            )]
        );
    }
}

#[tokio::test]
async fn a_lost_or_refused_codex_answer_settles_the_notice_without_claiming_a_write() {
    for (answer, expected) in [
        (
            outcome_unknown as fn() -> _,
            NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
        ),
        (
            transport_failed,
            NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
        ),
        (
            backend_unavailable,
            NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake),
        ),
        (
            no_active_turn,
            NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer),
        ),
    ] {
        assert_eq!(
            notice_outcome(ScriptedCodexRoute::running(answer)).await,
            expected
        );
    }
}

#[tokio::test]
async fn a_thread_codex_is_not_running_is_not_open_and_is_never_written() {
    for presence in [
        RoutePresence::NotRunning,
        RoutePresence::NotMine,
        RoutePresence::NotFound {
            reason: "Codex thread is missing".to_owned(),
        },
        RoutePresence::Unreachable {
            reason: "fixture".to_owned(),
        },
    ] {
        let route = ScriptedCodexRoute::new(presence, turn_started);
        let adapter = notice_adapter(route.clone(), manual_clock());
        assert!(matches!(
            adapter.ready(&mail_target(MACHINE)).await,
            Err(NoticeDeferred::NotOpen)
        ));
        assert!(route.writes().is_empty());
    }
    let route = ScriptedCodexRoute::running(turn_started);
    let adapter = notice_adapter(route, manual_clock());
    assert!(matches!(
        adapter.ready(&mail_target(OTHER_MACHINE)).await,
        Err(NoticeDeferred::UnprovedRecipient)
    ));
}

#[tokio::test]
async fn an_expired_or_retired_claim_is_never_handed_to_codex() {
    let route = ScriptedCodexRoute::running(turn_started);
    let clock = manual_clock();
    let adapter = notice_adapter(route.clone(), clock.clone());
    let target = mail_target(MACHINE);

    let (notice, _authority) = claimed_notice(&clock, target.clone());
    let Ok(run) = adapter.ready(&target).await else {
        panic!("a running thread yields a run");
    };
    clock
        .advance(Duration::from_secs(61))
        .expect("advance clock");
    assert_eq!(
        run.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::Expired)
    );

    let (notice, authority) = claimed_notice(&clock, target.clone());
    authority.close();
    let Ok(run) = adapter.ready(&target).await else {
        panic!("a running thread yields a run");
    };
    assert_eq!(
        run.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RunChanged)
    );
    assert!(route.writes().is_empty());
}

fn wake_adapter(route: Arc<ScriptedCodexRoute>) -> CodexAppServerWakeAdapter {
    CodexAppServerWakeAdapter {
        codex: notice_adapter(route, manual_clock()),
        label: "Build Mac".to_owned().try_into().expect("machine label"),
    }
}

#[tokio::test]
async fn auto_and_steer_wakes_reach_a_running_thread_in_the_requested_mode() {
    let accepted_at = manual_clock().utc_now();
    for (delivery, answer, native) in [
        (
            MessageDelivery::Auto,
            turn_started as fn() -> _,
            NativeMessageDelivery::Auto,
        ),
        (
            MessageDelivery::Steer,
            turn_steered,
            NativeMessageDelivery::Steer,
        ),
    ] {
        let route = ScriptedCodexRoute::running(answer);
        let outcome = wake_adapter(route.clone())
            .offer_wake(&wake_request(delivery, true))
            .await;
        assert_eq!(
            outcome,
            WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { accepted_at }))
        );
        let writes = route.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, SESSION);
        assert!(
            writes[0]
                .1
                .starts_with("⏰ Router wake @Build Mac · \"check the build\" · router://")
        );
        assert_eq!(writes[0].2, native);
    }
}

#[tokio::test]
async fn codex_refusals_and_lost_answers_settle_the_wake_by_mode() {
    for (delivery, answer, expected) in [
        (
            MessageDelivery::Steer,
            no_active_turn as fn() -> _,
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer)),
        ),
        (
            MessageDelivery::Auto,
            no_active_turn,
            Ok(WakeHandoverOutcome::Deferred),
        ),
        (
            MessageDelivery::Auto,
            backend_unavailable,
            Ok(WakeHandoverOutcome::Deferred),
        ),
        (
            MessageDelivery::Auto,
            outcome_unknown,
            Err(WakeHandoverUncertain),
        ),
        (
            MessageDelivery::Steer,
            transport_failed,
            Err(WakeHandoverUncertain),
        ),
    ] {
        let route = ScriptedCodexRoute::running(answer);
        assert_eq!(
            wake_adapter(route)
                .offer_wake(&wake_request(delivery, false))
                .await,
            WakeTierOutcome::Handled(expected)
        );
    }
}

#[tokio::test]
async fn a_wake_for_a_thread_codex_is_not_running_is_left_to_the_next_harness() {
    let route = ScriptedCodexRoute::new(RoutePresence::NotRunning, turn_started);
    assert_eq!(
        wake_adapter(route.clone())
            .offer_wake(&wake_request(MessageDelivery::Auto, false))
            .await,
        WakeTierOutcome::NotMine
    );
    assert!(route.writes().is_empty());
}

#[tokio::test]
async fn a_steer_codex_refuses_or_finds_no_turn_for_is_a_final_cannot_steer() {
    for (delivery, answer, expected) in [
        (
            MessageDelivery::Steer,
            steer_rejected as fn() -> _,
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer)),
        ),
        (
            MessageDelivery::Steer,
            active_turn_gone,
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer)),
        ),
        // An Auto wake was not asked to steer, so a refused steer waits for a later mark.
        (
            MessageDelivery::Auto,
            steer_rejected,
            Ok(WakeHandoverOutcome::Deferred),
        ),
        (
            MessageDelivery::Steer,
            steer_request_unavailable,
            Ok(WakeHandoverOutcome::Deferred),
        ),
    ] {
        let route = ScriptedCodexRoute::running(answer);
        assert_eq!(
            wake_adapter(route)
                .offer_wake(&wake_request(delivery, false))
                .await,
            WakeTierOutcome::Handled(expected)
        );
    }
}

#[tokio::test]
async fn a_notice_whose_steer_codex_refuses_is_definitely_not_written() {
    for answer in [steer_rejected, active_turn_gone] {
        assert_eq!(
            notice_outcome(ScriptedCodexRoute::running(answer)).await,
            NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
        );
    }
}

#[tokio::test]
async fn the_composite_settles_a_refused_codex_steer_without_reaching_the_terminal() {
    use crate::{
        claude_peer_notice_delivery::ClaudePeerWakeAdapter,
        composite_wake_delivery::{CompositeWakeDeliveryPort, WakeDeliveryTiers},
        push_delivery_test_support::{
            GENERATION, PeerRegistry, RecordingPeerWriter, ScriptedProof,
        },
    };
    use switchboard_message_custody::wake_handover::WakeDeliveryPort;
    // Arrange: Codex runs the thread and refuses the steer; the same id is also an open
    // terminal that would accept the wake.
    let registry = PeerRegistry::writable();
    for answer in [steer_rejected, active_turn_gone] {
        let writer = RecordingPeerWriter::written();
        let port = CompositeWakeDeliveryPort::new(
            MACHINE.parse().expect("machine"),
            Arc::new(ScriptedProof::Issued(GENERATION)),
            crate::composite_wake_delivery::tests::unrestricted_directory(),
            WakeDeliveryTiers {
                managed_acp: None,
                codex_app_server: Arc::new(wake_adapter(ScriptedCodexRoute::running(answer))),
                claude_peer: Arc::new(ClaudePeerWakeAdapter::new(
                    registry.terminals(writer.clone(), manual_clock()),
                    "Build Mac".to_owned().try_into().expect("machine label"),
                )),
            },
        );
        // Act
        let outcome = port
            .deliver_wake(wake_request(MessageDelivery::Steer, true))
            .await;
        // Assert
        assert_eq!(
            outcome,
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
        );
        assert!(writer.writes().is_empty());
    }
}

#[tokio::test]
async fn rex_codex_approval_auto_writes_are_final_even_on_refusal() {
    use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
    for (route, expected) in [
        (ScriptedCodexRoute::running(turn_started), Answer::Received),
        (ScriptedCodexRoute::running(steer_rejected), Answer::Failed),
        (
            ScriptedCodexRoute::running(outcome_unknown),
            Answer::NotKnown,
        ),
        (
            ScriptedCodexRoute::running(transport_failed),
            Answer::NotKnown,
        ),
    ] {
        let notice = notice_adapter(route.clone(), manual_clock());
        assert_eq!(
            notice
                .approval(&mail_target(MACHINE), "only the id".to_owned())
                .await,
            expected
        );
        assert!(
            matches!(route.writes().as_slice(),[(_,text,NativeMessageDelivery::Auto)] if text=="only the id")
        );
    }
}

#[tokio::test]
async fn approval_answers_not_here_for_not_found_and_failed_for_unreachable() {
    use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
    for (presence, expected) in [
        (
            RoutePresence::NotFound {
                reason: "Codex thread is missing".to_owned(),
            },
            Answer::NotHere,
        ),
        (RoutePresence::NotMine, Answer::NotHere),
        (RoutePresence::NotRunning, Answer::NotHere),
        (
            RoutePresence::Unreachable {
                reason: "Codex down".to_owned(),
            },
            Answer::Failed,
        ),
        (
            RoutePresence::LiveElsewhere { detail: None },
            Answer::Failed,
        ),
    ] {
        let route = ScriptedCodexRoute::new(presence, turn_started);
        let notice = notice_adapter(route.clone(), manual_clock());
        assert_eq!(
            notice
                .approval(&mail_target(MACHINE), "only the id".to_owned())
                .await,
            expected
        );
        assert!(route.writes().is_empty());
    }
}

#[tokio::test]
async fn sleeping_codex_checks_all_three_surfaces_before_writing() {
    use WakeHandoverOutcome::{Deferred, Refused};
    use WakeTierOutcome::{Handled, NotMine};
    use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
    let target = mail_target(MACHINE);
    let mut route = ScriptedCodexRoute::new(RoutePresence::Wakeable, turn_started);
    for (gate, notice, wake, approval) in [
        (
            ResumeGate::Closed,
            NoticeDeferred::NotOpen,
            Handled(Ok(Refused(MessageRefusal::SessionClosed))),
            Answer::NotHere,
        ),
        (
            ResumeGate::Fallback,
            NoticeDeferred::NotOpen,
            NotMine,
            Answer::NotHere,
        ),
        (
            ResumeGate::Defer,
            NoticeDeferred::WaitingForSession,
            Handled(Ok(Deferred)),
            Answer::Failed,
        ),
    ] {
        Arc::get_mut(&mut route).unwrap().gate = gate;
        let adapter = notice_adapter(route.clone(), manual_clock());
        assert_eq!(adapter.ready(&target).await.err(), Some(notice));
        assert_eq!(adapter.approval(&target, "id".into()).await, approval);
        assert_eq!(
            wake_adapter(route.clone())
                .offer_wake(&wake_request(MessageDelivery::Queue, false))
                .await,
            wake
        );
        assert!(route.writes().is_empty());
    }
    Arc::get_mut(&mut route).unwrap().gate = ResumeGate::Allow;
    let wakes = wake_adapter(route.clone());
    assert_eq!(
        wakes
            .offer_wake(&wake_request(MessageDelivery::Steer, false))
            .await,
        Handled(Ok(Refused(MessageRefusal::CannotSteer)))
    );
    assert!(route.writes().is_empty());
    assert!(matches!(
        wakes
            .offer_wake(&wake_request(MessageDelivery::Queue, false))
            .await,
        Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
    ));
    assert!(matches!(
        notice_outcome(route.clone()).await,
        NoticeWriteOutcome::Written { .. }
    ));
    assert_eq!(
        notice_adapter(route.clone(), manual_clock())
            .approval(&target, "id".into())
            .await,
        Answer::Received
    );
    assert_eq!(route.writes().len(), 3);
}

#[tokio::test]
async fn writer_conflict_is_a_proved_non_write_and_unsupported_queue_waits() {
    use collaboration_protocol::DeliveryRejectionReason as Reason;
    use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
    let route = ScriptedCodexRoute::new(RoutePresence::Wakeable, || {
        Ok(NativeDeliveryResult::not_submitted(
            "writer",
            false,
            UnsentCause::for_rejection(Reason::LiveElsewhere),
        ))
    });
    let request = wake_request(MessageDelivery::Queue, false);
    assert_eq!(
        wake_adapter(route.clone()).offer_wake(&request).await,
        WakeTierOutcome::NotMine
    );
    assert_eq!(
        notice_outcome(route.clone()).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake)
    );
    assert_eq!(
        notice_adapter(route, manual_clock())
            .approval(&request.target, "id".into())
            .await,
        Answer::NotHere
    );
    let busy = ScriptedCodexRoute::running(|| {
        Ok(NativeDeliveryResult::not_submitted(
            "queue",
            false,
            UnsentCause::for_rejection(Reason::QueueUnsupported),
        ))
    });
    assert_eq!(
        wake_adapter(busy).offer_wake(&request).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
}

#[path = "sleeping_codex_test.rs"]
mod sleeping_codex;

// Assemble the shipping Host ports with an isolated Codex inventory and
// credentials. Both admission and fallback must refer to the same chat.
mod codex_host_fixture {
    use super::*;
    use crate::{
        external_provider_supervisor::NoticeCredentials,
        host_push_delivery::{HostPushDelivery, HostTextRoutes},
        push_delivery_test_support::ScriptedProof,
        recipient_session_inventory::CodexSessionInventory,
    };
    use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
    use codex_native_integration::NativePayloadSchemas;
    use collaboration_runtime::{
        EndpointDirectory, NativeControlBackend, NativeGenerationGate, UnmaterializedThreadHolder,
    };
    use router_clock::ManualClock;
    use serde_json::json;
    use std::path::Path;
    use switchboard_credentials_store::{
        CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
    };
    use switchboard_message_custody::{
        fallback_nudge::{FallbackNudgePort, WaitingFallbackBatch},
        handover_notice::{AdmittedEndpoint, HarnessKind},
        recipient_sessions::{
            CombinedRecipientSessionDirectory, RecipientSessionSources, UnavailableSessionInventory,
        },
    };
    use switchboard_rex_delivery::{binding_registry::RexBindingRegistry, test_support::FakeRex};
    use workspace_ids::{ApprovalRequestId, MessageId};
    pub(super) const CENTRAL: &str = "019f0000-0000-7000-8000-00000000b001";

    #[derive(Default)]
    pub(super) struct RexFallback(pub(super) Mutex<Vec<WaitingFallbackBatch>>);

    impl FallbackNudgePort for RexFallback {
        fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
            self.0.lock().unwrap().push(batch);
        }
        fn notify_inbox_read(&self, _: &MailSessionRef, _: &[MessageId]) {}
        fn notify_approvals_observed(&self, _: &MailSessionRef, _: &[ApprovalRequestId]) {}
    }

    struct CodexEndpoint;
    impl AdmittedEndpoint for CodexEndpoint {
        fn endpoint<'a>(
            &'a self,
            target: &'a MailSessionRef,
        ) -> NoticeFuture<'a, Result<Option<HarnessKind>, ()>> {
            assert_eq!(target, &mail_target(MACHINE));
            Box::pin(std::future::ready(Ok(Some(HarnessKind::Codex))))
        }
    }

    async fn credentials(root: &Path, clock: &ManualClock) -> NoticeCredentials {
        let mut store = CredentialsStore::open_in_directory_with_clock(root, clock)
            .await
            .unwrap();
        let write = SessionCredentialWrite::new(
            CENTRAL.parse().unwrap(),
            MACHINE.parse().unwrap(),
            "019f0000-0000-7000-8000-000000002951".into(),
            "019f0000-0000-7000-8000-000000002952".into(),
            "019f0000-0000-7000-8000-000000002953".parse().unwrap(),
            StoredCredentialHarness::Codex,
            String::from(codex_endpoint().service_id),
            "codex-local".into(),
            SESSION.parse().unwrap(),
            vec![0x33; 32],
        )
        .unwrap();
        store
            .save_session_credential(&write, clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        let slot: NoticeCredentials = Arc::default();
        slot.set(Arc::new(tokio::sync::Mutex::new(store)))
            .ok()
            .unwrap();
        let resolved = crate::saved_session_program::lookup_by_central_id(slot.clone())(
            CENTRAL.parse().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(resolved.target, mail_target(MACHINE));
        assert!(matches!(
            resolved.program,
            Some(StoredCredentialHarness::Codex)
        ));
        slot
    }

    pub(super) async fn assemble(
        home: &Path,
        schemas: Arc<NativePayloadSchemas>,
        clock: Arc<ManualClock>,
        rex: Arc<FakeRex>,
        fallback: Arc<RexFallback>,
    ) -> Arc<HostPushDelivery> {
        let endpoint = codex_endpoint();
        let generation = json!({"serviceEpoch":endpoint.service_id,"generation":1});
        let socket = home.join("rpc.sock");
        let endpoints = EndpointDirectory::new(endpoint.service_id.clone());
        endpoints.publish(serde_json::from_value(json!({
            "endpoint":endpoint,"label":"scripted","availability":{"state":"available","observedAt":"2026-09-06T00:00:00Z"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"rpc.sock",
                "schemaDigest":schemas.schema_digest(),"generation":generation}]
        })).unwrap()).unwrap();
        let gate = NativeGenerationGate::default();
        gate.activate(
            serde_json::from_value(generation).unwrap(),
            socket,
            Some(schemas),
        )
        .unwrap();
        let holder = Arc::new(UnmaterializedThreadHolder::new());
        let inventory = CodexSessionInventory::new(home.to_owned(), holder.clone(), gate.clone());
        let route = CodexAppServerDeliveryRoute::new(
            endpoint.service_id.clone(),
            endpoints,
            NativeControlBackend {
                endpoint: endpoint.clone(),
                gate,
                codex_home: home.to_owned(),
            },
            holder,
        );
        let absent = Arc::new(UnavailableSessionInventory);
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(inventory),
            managed_providers: absent.clone(),
            claude_terminal: absent.clone(),
            antigravity_cli: absent,
        });

        let services = RexServices {
            nudge_enabled: true,
            registry: RexBindingRegistry::new(rex.clone()),
            delivery: rex.clone(),
            process: rex.clone(),
            admission: rex.clone(),
            open_chat: rex,
            clock: clock.clone(),
        };

        let peers = home.join("peers");
        Arc::new(HostPushDelivery {
            credentials: credentials(home, &clock).await,
            directory: Arc::new(directory),
            clock,
            rex: Some(services),
            fallback: Some(fallback),
            provider_supervisor: None,
            provider_store: None,
            ownership: None,
            helper_turn_notifier: None,
            endpoints: Arc::new(CodexEndpoint),
            routes: HostTextRoutes {
                codex_route: Arc::new(route),
                codex_endpoint: endpoint,
                claude_peer_socket: Arc::new(ClaudeCodePeerSocket::new(peers.clone())),
            },
            claude_sessions: Arc::new(ClaudeCodeSessionRegistry::new(peers)),
            machine_label: "Fixture".to_owned().try_into().unwrap(),
            proof_provider: Arc::new(ScriptedProof::None),
        })
    }
}

#[path = "sleeping_codex_scripted_test.rs"]
mod sleeping_codex_scripted;
