#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands a claimed notice to the one harness that runs its session: a managed ACP
//! session first, then a Codex app-server thread, then a Claude Code terminal.

use std::sync::Arc;

use switchboard_message_custody::handover_notice::{
    ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture, SessionRef as MailSessionRef,
};

/// The harnesses that can take a notice, in the order they are asked. A harness that
/// answers anything but `NotOpen` owns the answer, so a later harness is never asked
/// about a session an earlier one runs, even while that session is busy.
pub(crate) struct CompositeManagedNoticePort {
    fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    /// Present only when the Host supervises managed providers.
    managed_acp: Option<Arc<dyn ManagedNoticePort>>,
    codex_app_server: Arc<dyn ManagedNoticePort>,
    claude_peer: Arc<dyn ManagedNoticePort>,
}

impl CompositeManagedNoticePort {
    pub(crate) fn with_fallback(
        mut self,
        fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    ) -> Self {
        self.fallback = fallback;
        self
    }
    pub(crate) fn new(
        managed_acp: Option<Arc<dyn ManagedNoticePort>>,
        codex_app_server: Arc<dyn ManagedNoticePort>,
        claude_peer: Arc<dyn ManagedNoticePort>,
    ) -> Self {
        Self {
            fallback: None,
            managed_acp,
            codex_app_server,
            claude_peer,
        }
    }
}

impl ManagedNoticePort for CompositeManagedNoticePort {
    fn fallback_nudge(
        &self,
    ) -> Option<&dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort> {
        self.fallback.as_deref()
    }
    fn ready<'a>(
        &'a self,
        target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(async move {
            let tiers = self
                .managed_acp
                .iter()
                .chain([&self.codex_app_server, &self.claude_peer]);
            for tier in tiers {
                match tier.ready(target).await {
                    Err(NoticeDeferred::NotOpen) => {}
                    Ok(run) => return Ok(run),
                    Err(
                        deferred @ (NoticeDeferred::UnprovedRecipient
                        | NoticeDeferred::WaitingForSession
                        | NoticeDeferred::RunChanged),
                    ) => return Err(deferred),
                }
            }
            Err(NoticeDeferred::NotOpen)
        })
    }
}

#[cfg(test)]
#[path = "composite_notice_delivery_test.rs"]
mod tests;
