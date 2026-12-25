#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands inbox notices and wakes to a Codex app-server thread that is running now.

use std::sync::Arc;

use collaboration_contracts::{
    DeliveryContractError, DeliveryFuture, NativeDeliveryResult, NativeRefusalCode, RoutePresence,
    SessionDeliveryRoute, UnsentCause,
};
use collaboration_protocol::{
    DeliveryCorrelationId, DeliveryOutcome, EndpointRef, MachineLabel,
    MessageDelivery as NativeMessageDelivery, MessageText, SessionId, SessionRef,
};
use router_clock::RuntimeClock;
use switchboard_message_custody::{
    handover::{NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, MachineId, ManagedNoticePort, ManagedNoticeRun, NoticeAttemptId,
        NoticeDeferred, NoticeFuture, SessionRef as MailSessionRef,
    },
    wake_handover::{
        MessageDelivery, MessageRefusal, WakeDeliveryRequest, WakeHandoverOutcome,
        WakeHandoverUncertain,
    },
};

use crate::{
    composite_wake_delivery::{WakeDeliveryTier, WakeTierFuture, WakeTierOutcome},
    wake_notice::render_wake_notice,
};

/// One Host-composed text written into one Codex thread.
pub(crate) struct CodexHostText {
    pub(crate) target: SessionRef,
    pub(crate) text: MessageText,
    pub(crate) mode: NativeMessageDelivery,
    /// Names the write on the native wire, so a lost answer can never be replayed as new.
    pub(crate) attempt: NoticeAttemptId,
}

/// The Codex app-server route as notice and wake handover use it.
pub(crate) trait CodexHostTextRoute: Send + Sync {
    fn presence<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> DeliveryFuture<'call, RoutePresence>;
    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult>;
}

impl CodexHostTextRoute for collaboration_runtime::CodexAppServerDeliveryRoute {
    fn presence<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> DeliveryFuture<'call, RoutePresence> {
        SessionDeliveryRoute::presence(self, target)
    }

    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult> {
        Box::pin(async move {
            let attempt = String::from(text.attempt);
            let correlation = DeliveryCorrelationId::try_from(attempt.clone())
                .map_err(|_| DeliveryContractError::InvalidEvidence)?;
            let attempt = agent_automation::AttemptId::try_from(attempt)
                .map_err(|_| DeliveryContractError::InvalidEvidence)?;
            self.deliver_host_text(text.target, text.text, text.mode, correlation, attempt)
                .await
        })
    }
}

/// What the Codex route did with Host text, read from its typed result alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CodexWriteVerdict {
    /// Codex started, steered or queued the text.
    Accepted,
    /// Codex refused to steer: there was no active turn to steer, or the steer failed.
    SteerRefused,
    /// This schema has no thread/queue/add operation.
    QueueUnsupported,
    /// Nothing reached the thread.
    NotSubmitted,
    /// The text may have reached the thread.
    Unknown,
}

fn codex_write_verdict(
    result: &Result<NativeDeliveryResult, DeliveryContractError>,
) -> CodexWriteVerdict {
    let Ok(result) = result else {
        return CodexWriteVerdict::Unknown;
    };
    match result.unsent_cause() {
        Some(UnsentCause::Refused(NativeRefusalCode::Rejection(
            collaboration_protocol::DeliveryRejectionReason::QueueUnsupported,
        ))) => return CodexWriteVerdict::QueueUnsupported,
        Some(UnsentCause::Refused(
            NativeRefusalCode::NoActiveTurn | NativeRefusalCode::SteerFailed,
        )) => return CodexWriteVerdict::SteerRefused,
        Some(_) if codex_refused_the_steer(&result.receipt().outcome) => {
            return CodexWriteVerdict::SteerRefused;
        }
        Some(
            UnsentCause::RecipientUnknown
            | UnsentCause::Refused(_)
            | UnsentCause::Holdable { .. }
            | UnsentCause::InvalidInput
            | UnsentCause::ProcessingFailure,
        ) => return CodexWriteVerdict::NotSubmitted,
        None => {}
    }
    match &result.receipt().outcome {
        DeliveryOutcome::Started
        | DeliveryOutcome::Steered
        | DeliveryOutcome::StartedOrSteered
        | DeliveryOutcome::Queued
        | DeliveryOutcome::PeerMessageWritten => CodexWriteVerdict::Accepted,
        // An observed result never carries a refusal; one that does is not trusted.
        DeliveryOutcome::Unknown
        | DeliveryOutcome::NotSubmitted { .. }
        | DeliveryOutcome::Rejected(_) => CodexWriteVerdict::Unknown,
    }
}

/// A proved non-write on the steer path: Codex answered `turn/steer` with a rejection, or
/// `thread/turns/list` showed the active turn had already ended. Read from the typed
/// native failure the route emits, never from its human-readable text. A steer request
/// that could not be sent at all (the backend unavailable) is not a refusal.
fn codex_refused_the_steer(outcome: &DeliveryOutcome) -> bool {
    use collaboration_protocol::{NativeDeliveryFailureCause as Cause, NativeDeliveryOperation};
    let DeliveryOutcome::Rejected(rejection) = outcome else {
        return false;
    };
    rejection.native_failure.as_ref().is_some_and(|failure| {
        matches!(
            (failure.operation, failure.cause),
            (NativeDeliveryOperation::TurnSteer, Cause::NativeRejected)
                | (
                    NativeDeliveryOperation::ThreadTurnsList,
                    Cause::MissingActiveTurn
                )
        )
    })
}

/// The Codex thread a mail address names on this machine, or `None` for another machine
/// or a session id Codex cannot name.
fn local_codex_target(
    machine: &MachineId,
    codex_endpoint: &EndpointRef,
    target: &MailSessionRef,
) -> Option<SessionRef> {
    if &target.machine_id != machine {
        return None;
    }
    let session_id = SessionId::try_from(target.session_id.as_str().to_owned()).ok()?;
    Some(SessionRef {
        endpoint: codex_endpoint.clone(),
        session_id,
    })
}

async fn thread_is_running(route: &dyn CodexHostTextRoute, target: &SessionRef) -> bool {
    matches!(route.presence(target).await, Ok(RoutePresence::Running))
}

/// The Codex app-server tier of notice handover.
pub(crate) struct CodexAppServerNoticeAdapter {
    route: Arc<dyn CodexHostTextRoute>,
    codex_endpoint: EndpointRef,
    machine: MachineId,
    clock: Arc<dyn RuntimeClock>,
}

impl CodexAppServerNoticeAdapter {
    pub(crate) async fn approval(
        &self,
        mail: &MailSessionRef,
        prompt: String,
    ) -> switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery {
        use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
        let Some(target) = local_codex_target(&self.machine, &self.codex_endpoint, mail) else {
            return Answer::NotHere;
        };
        match self.route.presence(&target).await {
            Ok(RoutePresence::Running) => {}
            Ok(RoutePresence::NotMine | RoutePresence::NotRunning | RoutePresence::Wakeable) => {
                return Answer::NotHere;
            }
            Ok(RoutePresence::LiveElsewhere { .. } | RoutePresence::Unreachable { .. })
            | Err(_) => return Answer::Failed,
        }
        let Ok(text) = MessageText::try_from(prompt) else {
            return Answer::Failed;
        };
        let result = self
            .route
            .write_host_text(CodexHostText {
                target,
                text,
                mode: NativeMessageDelivery::Auto,
                attempt: NoticeAttemptId::mint(self.clock.utc_now()),
            })
            .await;
        match codex_write_verdict(&result) {
            CodexWriteVerdict::Accepted => Answer::Received,
            CodexWriteVerdict::SteerRefused
            | CodexWriteVerdict::QueueUnsupported
            | CodexWriteVerdict::NotSubmitted
            | CodexWriteVerdict::Unknown => Answer::Failed,
        }
    }

    pub(crate) fn new(
        route: Arc<dyn CodexHostTextRoute>,
        codex_endpoint: EndpointRef,
        machine: MachineId,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            route,
            codex_endpoint,
            machine,
            clock,
        }
    }
}

impl ManagedNoticePort for CodexAppServerNoticeAdapter {
    fn ready<'a>(
        &'a self,
        target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(async move {
            if target.machine_id != self.machine {
                return Err(NoticeDeferred::UnprovedRecipient);
            }
            let local_target = local_codex_target(&self.machine, &self.codex_endpoint, target)
                .ok_or(NoticeDeferred::UnprovedRecipient)?;
            // A thread Codex has not loaded is not open: a notice never loads one.
            if !thread_is_running(self.route.as_ref(), &local_target).await {
                return Err(NoticeDeferred::NotOpen);
            }
            Ok(Box::new(CodexAppServerNoticeRun {
                route: self.route.clone(),
                target: target.clone(),
                local_target,
                clock: self.clock.clone(),
            }) as Box<dyn ManagedNoticeRun>)
        })
    }
}

struct CodexAppServerNoticeRun {
    route: Arc<dyn CodexHostTextRoute>,
    target: MailSessionRef,
    local_target: SessionRef,
    clock: Arc<dyn RuntimeClock>,
}

impl ManagedNoticeRun for CodexAppServerNoticeRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        Box::pin(async move {
            use NoticePreTakeRefusal::{CannotSteer, Expired, RejectedBeforeTake, RunChanged};
            if notice.target() != &self.target {
                return NoticeWriteOutcome::DefinitelyNotWritten(RunChanged);
            }
            let taken_at = self.clock.utc_now();
            if !notice.can_take_at(self.clock.as_ref(), taken_at) {
                return NoticeWriteOutcome::DefinitelyNotWritten(Expired);
            }
            if notice.while_live(|| ()).is_none() {
                return NoticeWriteOutcome::DefinitelyNotWritten(RunChanged);
            }
            let Ok(text) = MessageText::try_from(notice.text()) else {
                return NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake);
            };
            let written = self
                .route
                .write_host_text(CodexHostText {
                    target: self.local_target,
                    text,
                    mode: NativeMessageDelivery::Auto,
                    attempt: notice.attempt(),
                })
                .await;
            match codex_write_verdict(&written) {
                CodexWriteVerdict::Accepted => NoticeWriteOutcome::Written { taken_at },
                CodexWriteVerdict::SteerRefused => {
                    NoticeWriteOutcome::DefinitelyNotWritten(CannotSteer)
                }
                CodexWriteVerdict::QueueUnsupported | CodexWriteVerdict::NotSubmitted => {
                    NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake)
                }
                CodexWriteVerdict::Unknown => {
                    NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
                }
            }
        })
    }
}

/// The Codex app-server tier of wake handover. It answers only for a running thread.
pub(crate) struct CodexAppServerWakeAdapter {
    route: Arc<dyn CodexHostTextRoute>,
    codex_endpoint: EndpointRef,
    machine: MachineId,
    machine_label: MachineLabel,
    clock: Arc<dyn RuntimeClock>,
}

impl CodexAppServerWakeAdapter {
    pub(crate) fn new(
        route: Arc<dyn CodexHostTextRoute>,
        codex_endpoint: EndpointRef,
        machine: MachineId,
        machine_label: MachineLabel,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            route,
            codex_endpoint,
            machine,
            machine_label,
            clock,
        }
    }

    async fn write_wake(
        &self,
        request: &WakeDeliveryRequest,
        local_target: SessionRef,
    ) -> Result<WakeHandoverOutcome, WakeHandoverUncertain> {
        let Some(text) = render_wake_notice(&self.machine, &self.machine_label, request)
            .and_then(|rendered| MessageText::try_from(rendered).ok())
        else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        let written = self
            .route
            .write_host_text(CodexHostText {
                target: local_target,
                text,
                mode: native_delivery(request.delivery),
                attempt: NoticeAttemptId::mint(self.clock.utc_now()),
            })
            .await;
        match codex_write_verdict(&written) {
            CodexWriteVerdict::Accepted => Ok(WakeHandoverOutcome::Accepted {
                accepted_at: self.clock.utc_now(),
            }),
            CodexWriteVerdict::SteerRefused if request.delivery == MessageDelivery::Steer => {
                Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
            }
            CodexWriteVerdict::QueueUnsupported if request.delivery == MessageDelivery::Queue => {
                Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotQueue))
            }
            CodexWriteVerdict::QueueUnsupported
            | CodexWriteVerdict::SteerRefused
            | CodexWriteVerdict::NotSubmitted => Ok(WakeHandoverOutcome::Deferred),
            CodexWriteVerdict::Unknown => Err(WakeHandoverUncertain),
        }
    }
}

impl WakeDeliveryTier for CodexAppServerWakeAdapter {
    fn offer_wake<'call>(
        &'call self,
        request: &'call WakeDeliveryRequest,
    ) -> WakeTierFuture<'call> {
        Box::pin(async move {
            let Some(local_target) =
                local_codex_target(&self.machine, &self.codex_endpoint, &request.target)
            else {
                return WakeTierOutcome::NotMine;
            };
            if !thread_is_running(self.route.as_ref(), &local_target).await {
                return WakeTierOutcome::NotMine;
            }
            WakeTierOutcome::Handled(self.write_wake(request, local_target).await)
        })
    }
}

fn native_delivery(mode: MessageDelivery) -> NativeMessageDelivery {
    match mode {
        MessageDelivery::Auto => NativeMessageDelivery::Auto,
        MessageDelivery::Queue => NativeMessageDelivery::Queue,
        MessageDelivery::Steer => NativeMessageDelivery::Steer,
    }
}

#[cfg(test)]
#[path = "codex_wake_delivery_test.rs"]
mod wake_delivery_tests;

#[cfg(test)]
#[path = "codex_app_server_notice_delivery_test.rs"]
mod tests;
