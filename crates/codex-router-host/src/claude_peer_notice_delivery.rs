#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands inbox notices and wakes to an open Claude Code terminal over its peer socket.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use claude_code_peer_messaging::{
    ClaudeCodePeerSocket, ClaudeCodeSessionRegistry, PeerSessionLookup, PeerSessionRecord,
    PeerSocketWriteOutcome,
};
use collaboration_protocol::{MachineLabel, SessionId};
use router_clock::{RuntimeClock, timeout};
use switchboard_message_custody::{
    handover::{NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, MachineId, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred,
        NoticeFuture, SessionRef as MailSessionRef,
    },
    wake_handover::{
        MessageDelivery, MessageRefusal, WakeDeliveryRequest, WakeHandoverOutcome,
        WakeHandoverUncertain,
    },
};

use crate::{
    claude_code_peer_delivery_route::PeerLookupFailure,
    composite_wake_delivery::{WakeDeliveryTier, WakeTierFuture, WakeTierOutcome},
    wake_notice::render_wake_notice,
};

pub type PeerWriteFuture<'call> =
    Pin<Box<dyn Future<Output = PeerSocketWriteOutcome> + Send + 'call>>;

/// Writes one user message into an open Claude Code terminal.
pub trait ClaudePeerMessageWriter: Send + Sync {
    fn write_user_message<'call>(
        &'call self,
        peer: &'call PeerSessionRecord,
        message: &'call str,
    ) -> PeerWriteFuture<'call>;
}

impl ClaudePeerMessageWriter for ClaudeCodePeerSocket {
    fn write_user_message<'call>(
        &'call self,
        peer: &'call PeerSessionRecord,
        message: &'call str,
    ) -> PeerWriteFuture<'call> {
        Box::pin(ClaudeCodePeerSocket::write_user_message(
            self, peer, message,
        ))
    }
}

/// The Claude Code terminals of this machine and the writer that reaches them.
#[derive(Clone)]
pub(crate) struct ClaudePeerTerminals {
    pub(crate) machine: MachineId,
    pub(crate) registry: Arc<ClaudeCodeSessionRegistry>,
    pub(crate) writer: Arc<dyn ClaudePeerMessageWriter>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
}

/// What the Claude Code terminal tier decided for one approval notice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalApprovalOutcome {
    /// Registry was read and confirmed no Claude Code terminal holds this session (`Absent`
    /// or foreign machine). Safe to load a managed run.
    NotHere,
    /// Registry lookup could not be completed (`LiveUnreadable`, unreadable folder, join
    /// error, or lookup exceeded the 5 s budget). Nothing was written, so this is NOT
    /// "perhaps told": retry on the wake's pauses and re-check the terminal before loading.
    LookupUnavailable,
    /// Open in a Claude Code terminal the Router cannot write to, while Rex fallback is
    /// enabled: do not wake a managed run; send the Rex fallback nudge at once and answer
    /// `NotHere`.
    FallbackNudge,
    /// Terminal answered definitively (`Received`, `NotKnown` after a write started, or
    /// `Failed` for `Ambiguous`, `LiveUnsupported` without Rex, or `NotSubmitted`).
    Answered(switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery),
}

impl ClaudePeerTerminals {
    pub(crate) async fn write_exhaustion_notice(
        &self,
        target: &MailSessionRef,
        text: &str,
    ) -> switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery {
        self.approval(target, text, false).await
    }

    pub(crate) async fn approval(
        &self,
        target: &MailSessionRef,
        prompt: &str,
        rex_enabled: bool,
    ) -> switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery {
        use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
        match self
            .approval_outcome(target, prompt, rex_enabled, Duration::from_secs(5), || {})
            .await
        {
            TerminalApprovalOutcome::NotHere | TerminalApprovalOutcome::FallbackNudge => {
                Answer::NotHere
            }
            TerminalApprovalOutcome::LookupUnavailable => Answer::Failed,
            TerminalApprovalOutcome::Answered(answer) => answer,
        }
    }

    /// Inspects the Claude terminal registry within `budget` BEFORE writing, invoking
    /// `on_before_write` only once a writable peer is confirmed so a slow or unreadable
    /// registry lookup is typed as `LookupUnavailable` (never `NotKnown` / "perhaps told").
    pub(crate) async fn approval_outcome(
        &self,
        target: &MailSessionRef,
        prompt: &str,
        rex_enabled: bool,
        budget: Duration,
        on_before_write: impl FnOnce(),
    ) -> TerminalApprovalOutcome {
        use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
        let Ok(lookup) = timeout(self.clock.as_ref(), budget, self.lookup(target)).await else {
            return TerminalApprovalOutcome::LookupUnavailable;
        };
        match lookup {
            None | Some(Ok(PeerSessionLookup::Absent)) => TerminalApprovalOutcome::NotHere,
            Some(Err(_)) => TerminalApprovalOutcome::LookupUnavailable,
            Some(Ok(PeerSessionLookup::LiveUnsupported { .. })) if rex_enabled => {
                TerminalApprovalOutcome::FallbackNudge
            }
            Some(Ok(
                PeerSessionLookup::Ambiguous { .. } | PeerSessionLookup::LiveUnsupported { .. },
            )) => TerminalApprovalOutcome::Answered(Answer::Failed),
            Some(Ok(PeerSessionLookup::Writable(peer))) => {
                on_before_write();
                let write = self.writer.write_user_message(&peer, prompt);
                let answer = match timeout(self.clock.as_ref(), budget, write).await {
                    Ok(PeerSocketWriteOutcome::Written) => Answer::Received,
                    Ok(PeerSocketWriteOutcome::NotSubmitted { .. }) => Answer::Failed,
                    Ok(PeerSocketWriteOutcome::Unknown { .. }) | Err(_) => Answer::NotKnown,
                };
                TerminalApprovalOutcome::Answered(answer)
            }
        }
    }

    /// Checks whether a Claude terminal holds `target` right before a managed wake loads it.
    pub(crate) async fn check_before_load(
        &self,
        target: &MailSessionRef,
        budget: Duration,
    ) -> crate::external_provider_supervisor::TerminalPreLoadCheck {
        use crate::external_provider_supervisor::TerminalPreLoadCheck;
        let Ok(lookup) = timeout(self.clock.as_ref(), budget, self.lookup(target)).await else {
            return TerminalPreLoadCheck::Unavailable;
        };
        match lookup {
            None | Some(Ok(PeerSessionLookup::Absent)) => TerminalPreLoadCheck::Absent,
            Some(Err(_)) => TerminalPreLoadCheck::Unavailable,
            Some(Ok(
                PeerSessionLookup::Writable(_)
                | PeerSessionLookup::LiveUnsupported { .. }
                | PeerSessionLookup::Ambiguous { .. },
            )) => TerminalPreLoadCheck::LiveElsewhere,
        }
    }

    /// `None` for another machine or a session id no Claude Code terminal can hold.
    async fn lookup(
        &self,
        target: &MailSessionRef,
    ) -> Option<Result<PeerSessionLookup, PeerLookupFailure>> {
        if target.machine_id != self.machine {
            return None;
        }
        let session_id = SessionId::try_from(target.session_id.as_str().to_owned()).ok()?;
        let registry = Arc::clone(&self.registry);
        Some(
            match tokio::task::spawn_blocking(move || registry.lookup(&session_id)).await {
                Ok(Ok(lookup)) => Ok(lookup),
                Ok(Err(error)) => Err(error.into()),
                Err(error) => Err(error.into()),
            },
        )
    }
}

/// The Claude Code peer tier of notice handover.
pub(crate) struct ClaudePeerNoticeAdapter {
    terminals: ClaudePeerTerminals,
}

impl ClaudePeerNoticeAdapter {
    pub(crate) fn new(terminals: ClaudePeerTerminals) -> Self {
        Self { terminals }
    }
}

impl ManagedNoticePort for ClaudePeerNoticeAdapter {
    fn ready<'a>(
        &'a self,
        target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(async move {
            match self.terminals.lookup(target).await {
                Some(Ok(PeerSessionLookup::Writable(peer))) => Ok(Box::new(ClaudePeerNoticeRun {
                    terminals: self.terminals.clone(),
                    target: target.clone(),
                    peer,
                })
                    as Box<dyn ManagedNoticeRun>),
                Some(Ok(PeerSessionLookup::Absent)) => Err(NoticeDeferred::NotOpen),
                Some(Ok(PeerSessionLookup::LiveUnsupported { .. })) => Err(NoticeDeferred::NoWayIn),
                None | Some(Ok(PeerSessionLookup::Ambiguous { .. }) | Err(_)) => {
                    Err(NoticeDeferred::UnprovedRecipient)
                }
            }
        })
    }
}

struct ClaudePeerNoticeRun {
    terminals: ClaudePeerTerminals,
    target: MailSessionRef,
    peer: PeerSessionRecord,
}

impl ManagedNoticeRun for ClaudePeerNoticeRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        Box::pin(async move {
            use NoticePreTakeRefusal::{Expired, RejectedBeforeTake, RunChanged};
            if notice.target() != &self.target {
                return NoticeWriteOutcome::DefinitelyNotWritten(RunChanged);
            }
            let clock = self.terminals.clock.as_ref();
            let taken_at = clock.utc_now();
            if !notice.can_take_at(clock, taken_at) {
                return NoticeWriteOutcome::DefinitelyNotWritten(Expired);
            }
            if notice.while_live(|| ()).is_none() {
                return NoticeWriteOutcome::DefinitelyNotWritten(RunChanged);
            }
            match self
                .terminals
                .writer
                .write_user_message(&self.peer, &notice.text())
                .await
            {
                PeerSocketWriteOutcome::Written => NoticeWriteOutcome::Written { taken_at },
                PeerSocketWriteOutcome::NotSubmitted { .. } => {
                    NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake)
                }
                PeerSocketWriteOutcome::Unknown { .. } => {
                    NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
                }
            }
        })
    }
}

/// The Claude Code peer tier of wake handover. A terminal has one way in, a user
/// message, so `Auto` and `Steer` both write the wake and `Queue` waits.
pub(crate) struct ClaudePeerWakeAdapter {
    rex_enabled: bool,
    terminals: ClaudePeerTerminals,
    machine_label: MachineLabel,
}

impl ClaudePeerWakeAdapter {
    pub(crate) fn with_rex(mut self, enabled: bool) -> Self {
        self.rex_enabled = enabled;
        self
    }
    pub(crate) fn new(terminals: ClaudePeerTerminals, machine_label: MachineLabel) -> Self {
        Self {
            rex_enabled: false,
            terminals,
            machine_label,
        }
    }

    async fn write_wake(
        &self,
        request: &WakeDeliveryRequest,
        peer: &PeerSessionRecord,
    ) -> Result<WakeHandoverOutcome, WakeHandoverUncertain> {
        match request.delivery {
            MessageDelivery::Auto | MessageDelivery::Steer => {}
            // The peer socket cannot queue behind a running turn.
            MessageDelivery::Queue => return Ok(WakeHandoverOutcome::Deferred),
        }
        let Some(rendered) =
            render_wake_notice(&self.terminals.machine, &self.machine_label, request)
        else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        match self
            .terminals
            .writer
            .write_user_message(peer, &rendered)
            .await
        {
            PeerSocketWriteOutcome::Written => Ok(WakeHandoverOutcome::Accepted {
                accepted_at: self.terminals.clock.utc_now(),
            }),
            PeerSocketWriteOutcome::NotSubmitted { .. } => Ok(WakeHandoverOutcome::Deferred),
            PeerSocketWriteOutcome::Unknown { .. } => Err(WakeHandoverUncertain),
        }
    }
}

impl WakeDeliveryTier for ClaudePeerWakeAdapter {
    fn offer_wake<'call>(
        &'call self,
        request: &'call WakeDeliveryRequest,
    ) -> WakeTierFuture<'call> {
        Box::pin(async move {
            let outcome = match self.terminals.lookup(&request.target).await {
                None | Some(Ok(PeerSessionLookup::Absent)) => return WakeTierOutcome::NotMine,
                Some(Ok(PeerSessionLookup::Writable(peer))) => {
                    self.write_wake(request, &peer).await
                }
                Some(Ok(PeerSessionLookup::Ambiguous { .. })) => Ok(WakeHandoverOutcome::Refused(
                    MessageRefusal::AmbiguousSession,
                )),
                Some(Ok(PeerSessionLookup::LiveUnsupported { .. })) if self.rex_enabled => {
                    return WakeTierOutcome::NotMine;
                }
                Some(Ok(PeerSessionLookup::LiveUnsupported { .. }) | Err(_)) => {
                    Ok(WakeHandoverOutcome::Deferred)
                }
            };
            WakeTierOutcome::Handled(outcome)
        })
    }
}

#[cfg(test)]
#[path = "claude_peer_notice_delivery_test.rs"]
mod tests;
