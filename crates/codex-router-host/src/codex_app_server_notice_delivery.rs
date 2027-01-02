#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands inbox notices and wakes to a Codex app-server thread that can accept them.

use std::sync::Arc;

use collaboration_contracts::{
    DeliveryFuture, LoadPolicy, NativeDeliveryResult, RoutePresence, SessionDeliveryRoute,
};
use collaboration_protocol::{
    EndpointRef, MachineLabel, MessageDelivery as NativeMessageDelivery, MessageText, SessionId,
    SessionRef,
};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, CodexHostText, CodexWriteVerdict, codex_write_verdict,
};
use router_clock::RuntimeClock;
use switchboard_message_custody::recipient_sessions::{
    DeliveryKind, RecipientSessionDirectory, SavedDelivery,
};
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
use switchboard_rex_delivery::registrar::{LiveTerminalPresence, RexServices};

use crate::{
    composite_wake_delivery::{WakeDeliveryTier, WakeTierFuture, WakeTierOutcome},
    wake_notice::render_wake_notice,
};

/// The Codex app-server route as notice and wake handover use it.
pub(crate) trait CodexHostTextRoute: Send + Sync {
    fn presence<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> DeliveryFuture<'call, RoutePresence>;
    fn before_resume<'a>(
        &'a self,
        mail: &'a MailSessionRef,
        target: &'a SessionRef,
        kind: DeliveryKind,
    ) -> futures_util::future::BoxFuture<'a, ResumeGate>;
    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeGate {
    Allow,
    Fallback,
    Closed,
    Defer,
}
pub(crate) struct GuardedCodexRoute {
    pub route: Arc<CodexAppServerDeliveryRoute>,
    pub directory: Arc<dyn RecipientSessionDirectory>,
    pub rex: Option<RexServices>,
}
// A bare route (account exhaustion) has no custody or terminal guard. It stays loaded-only.
impl CodexHostTextRoute for CodexAppServerDeliveryRoute {
    fn presence<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, RoutePresence> {
        SessionDeliveryRoute::presence(self, target)
    }
    fn before_resume<'a>(
        &'a self,
        _: &'a MailSessionRef,
        _: &'a SessionRef,
        _: DeliveryKind,
    ) -> futures_util::future::BoxFuture<'a, ResumeGate> {
        Box::pin(std::future::ready(ResumeGate::Fallback))
    }
    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult> {
        Box::pin(CodexAppServerDeliveryRoute::write_host_text(self, text))
    }
}
impl CodexHostTextRoute for GuardedCodexRoute {
    fn presence<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, RoutePresence> {
        SessionDeliveryRoute::presence(self.route.as_ref(), target)
    }
    fn before_resume<'a>(
        &'a self,
        mail: &'a MailSessionRef,
        target: &'a SessionRef,
        kind: DeliveryKind,
    ) -> futures_util::future::BoxFuture<'a, ResumeGate> {
        Box::pin(async move {
            match self.directory.saved_delivery(&mail.session_id, kind).await {
                SavedDelivery::Closed => return ResumeGate::Closed,
                SavedDelivery::Unavailable => return ResumeGate::Defer,
                SavedDelivery::Unrestricted => {}
            }
            if let Some(rex) = &self.rex {
                match rex.live_terminal_status(mail).await {
                    LiveTerminalPresence::Live => return ResumeGate::Fallback,
                    LiveTerminalPresence::Unknown => {
                        tracing::warn!("Cannot establish Codex terminal ownership");
                        return ResumeGate::Defer;
                    }
                    LiveTerminalPresence::Absent => {}
                }
            }
            match self.route.can_resume(target).await {
                Ok(true) => ResumeGate::Allow,
                Ok(false) => ResumeGate::Closed,
                Err(_) => ResumeGate::Defer,
            }
        })
    }
    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult> {
        Box::pin(self.route.write_host_text(text))
    }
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
        let load_policy = match self
            .admission(mail, &target, NoticeDeferred::UnprovedRecipient)
            .await
        {
            Ok(policy) => policy,
            Err(NoticeDeferred::NotOpen) => return Answer::NotHere,
            Err(_) => return Answer::Failed,
        };
        let Ok(text) = MessageText::try_from(prompt) else {
            return Answer::Failed;
        };
        let result = self
            .route
            .write_host_text(CodexHostText {
                target,
                load_policy,
                text,
                mode: NativeMessageDelivery::Auto,
                attempt: NoticeAttemptId::mint(self.clock.utc_now()).into(),
            })
            .await;
        match codex_write_verdict(&result) {
            CodexWriteVerdict::LiveElsewhere | CodexWriteVerdict::Archived => Answer::NotHere,
            CodexWriteVerdict::Accepted => Answer::Received,
            CodexWriteVerdict::SteerRefused | CodexWriteVerdict::NotSubmitted => Answer::Failed,
            CodexWriteVerdict::Unknown => Answer::NotKnown,
        }
    }

    async fn admission(
        &self,
        mail: &MailSessionRef,
        target: &SessionRef,
        unavailable: NoticeDeferred,
    ) -> Result<LoadPolicy, NoticeDeferred> {
        match self.route.presence(target).await {
            Ok(RoutePresence::Running) => Ok(LoadPolicy::LoadedOnly),
            Ok(RoutePresence::Wakeable) => match self
                .route
                .before_resume(mail, target, DeliveryKind::Message)
                .await
            {
                ResumeGate::Allow => Ok(LoadPolicy::MayLoad),
                ResumeGate::Fallback | ResumeGate::Closed => Err(NoticeDeferred::NotOpen),
                ResumeGate::Defer => Err(NoticeDeferred::WaitingForSession),
            },
            Ok(
                RoutePresence::NotMine | RoutePresence::NotFound { .. } | RoutePresence::NotRunning,
            ) => Err(NoticeDeferred::NotOpen),
            Ok(RoutePresence::Unreachable { .. } | RoutePresence::LiveElsewhere { .. })
            | Err(_) => Err(unavailable),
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
            let local_target = local_codex_target(&self.machine, &self.codex_endpoint, target)
                .ok_or(NoticeDeferred::UnprovedRecipient)?;
            let load_policy = self
                .admission(target, &local_target, NoticeDeferred::NotOpen)
                .await?;
            Ok(Box::new(CodexAppServerNoticeRun {
                load_policy,
                route: self.route.clone(),
                target: target.clone(),
                local_target,
                clock: self.clock.clone(),
            }) as Box<dyn ManagedNoticeRun>)
        })
    }
}

struct CodexAppServerNoticeRun {
    load_policy: LoadPolicy,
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
                    load_policy: self.load_policy,
                    target: self.local_target,
                    text,
                    mode: NativeMessageDelivery::Auto,
                    attempt: notice.attempt().into(),
                })
                .await;
            match codex_write_verdict(&written) {
                CodexWriteVerdict::Accepted => NoticeWriteOutcome::Written { taken_at },
                CodexWriteVerdict::SteerRefused => {
                    NoticeWriteOutcome::DefinitelyNotWritten(CannotSteer)
                }
                CodexWriteVerdict::LiveElsewhere
                | CodexWriteVerdict::Archived
                | CodexWriteVerdict::NotSubmitted => {
                    NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake)
                }
                CodexWriteVerdict::Unknown => {
                    NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
                }
            }
        })
    }
}

/// The Codex app-server tier of wake handover.
pub(crate) struct CodexAppServerWakeAdapter {
    pub(crate) codex: CodexAppServerNoticeAdapter,
    pub(crate) label: MachineLabel,
}

impl CodexAppServerWakeAdapter {
    async fn write_wake(
        &self,
        request: &WakeDeliveryRequest,
        local_target: SessionRef,
        load_policy: LoadPolicy,
    ) -> WakeTierOutcome {
        use WakeTierOutcome::Handled;
        let Some(text) = render_wake_notice(&self.codex.machine, &self.label, request)
            .and_then(|rendered| MessageText::try_from(rendered).ok())
        else {
            return Handled(Ok(WakeHandoverOutcome::Deferred));
        };
        // A proved non-write is offered again on a later mark under a fresh attempt.
        let written = self
            .codex
            .route
            .write_host_text(CodexHostText {
                load_policy,
                target: local_target,
                text,
                mode: native_delivery(request.delivery),
                attempt: NoticeAttemptId::mint(self.codex.clock.utc_now()).into(),
            })
            .await;
        Handled(match codex_write_verdict(&written) {
            CodexWriteVerdict::LiveElsewhere => return WakeTierOutcome::NotMine,
            CodexWriteVerdict::Archived => {
                Ok(WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed))
            }
            CodexWriteVerdict::Accepted => Ok(WakeHandoverOutcome::Accepted {
                accepted_at: self.codex.clock.utc_now(),
            }),
            CodexWriteVerdict::SteerRefused if request.delivery == MessageDelivery::Steer => {
                Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
            }
            CodexWriteVerdict::SteerRefused | CodexWriteVerdict::NotSubmitted => {
                Ok(WakeHandoverOutcome::Deferred)
            }
            CodexWriteVerdict::Unknown => Err(WakeHandoverUncertain),
        })
    }
}

impl WakeDeliveryTier for CodexAppServerWakeAdapter {
    fn offer_wake<'call>(
        &'call self,
        request: &'call WakeDeliveryRequest,
    ) -> WakeTierFuture<'call> {
        Box::pin(async move {
            let Some(local_target) = local_codex_target(
                &self.codex.machine,
                &self.codex.codex_endpoint,
                &request.target,
            ) else {
                return WakeTierOutcome::NotMine;
            };
            use WakeHandoverOutcome::{Deferred, Refused};
            use WakeTierOutcome::{Handled, NotMine};
            let policy = match self.codex.route.presence(&local_target).await {
                Ok(RoutePresence::Running) => LoadPolicy::LoadedOnly,
                Ok(RoutePresence::Wakeable) if request.delivery == MessageDelivery::Steer => {
                    return Handled(Ok(Refused(MessageRefusal::CannotSteer)));
                }
                Ok(RoutePresence::Wakeable) => match self
                    .codex
                    .route
                    .before_resume(&request.target, &local_target, DeliveryKind::Wake)
                    .await
                {
                    ResumeGate::Fallback => return NotMine,
                    ResumeGate::Closed => {
                        return Handled(Ok(Refused(MessageRefusal::SessionClosed)));
                    }
                    ResumeGate::Defer => return Handled(Ok(Deferred)),
                    ResumeGate::Allow => LoadPolicy::MayLoad,
                },
                _ => return NotMine,
            };
            self.write_wake(request, local_target, policy).await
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
#[path = "codex_app_server_notice_delivery_test.rs"]
mod tests;
