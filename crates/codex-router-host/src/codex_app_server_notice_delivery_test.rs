#![forbid(unsafe_code)]
//! Notice and wake handover to a Codex app-server thread, against a scripted route that
//! answers with the typed results the real route emits. The real route's own handling of
//! Host text is proved against a native socket in collaboration-service.

use super::*;
use std::{sync::Mutex, time::Duration};

use collaboration_protocol::DeliveryClientReceipt;

use crate::push_delivery_test_support::{
    MACHINE, OTHER_MACHINE, SESSION, claimed_notice, mail_target, manual_clock, wake_request,
};

/// A recorded Host-text write: the thread, the words and the native mode.
type RecordedWrite = (String, String, NativeMessageDelivery);

struct ScriptedCodexRoute {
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
        RoutePresence::Wakeable,
        RoutePresence::NotRunning,
        RoutePresence::NotMine,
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
    CodexAppServerWakeAdapter::new(
        route,
        codex_endpoint(),
        MACHINE.parse().expect("machine"),
        "Build Mac".to_owned().try_into().expect("machine label"),
        manual_clock(),
    )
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
    let route = ScriptedCodexRoute::new(RoutePresence::Wakeable, turn_started);
    assert_eq!(
        wake_adapter(route.clone())
            .offer_wake(&wake_request(MessageDelivery::Auto, false))
            .await,
        WakeTierOutcome::NotMine
    );
    assert!(route.writes().is_empty());
}
