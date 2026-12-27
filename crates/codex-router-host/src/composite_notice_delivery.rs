#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands a claimed notice to the one harness that runs its session: a managed ACP
//! session first, then a Codex app-server thread, then a Claude Code terminal.

use std::sync::Arc;

use switchboard_message_custody::handover_notice::{
    AdmittedEndpoint, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    SessionRef as MailSessionRef,
};

use crate::{
    recipient_inventory_readability::InventoryReadabilityLog,
    saved_session_program::{AwakeTierPlan, SavedProgramLookup},
};

/// The harnesses that can take a notice, in the order they are asked. A harness that
/// answers anything but `NotOpen` owns the answer, so a later harness is never asked
/// about a session an earlier one runs, even while that session is busy.
///
/// When a session's saved program is known from `credentials.sqlite`, only its own awake
/// harness is asked (`Codex` asks Codex only, `Claude` asks Claude only, `Cursor` and
/// `Antigravity` ask neither). A session without a saved program, or when the saved
/// program store cannot be read, keeps Codex then Claude.
pub(crate) struct CompositeManagedNoticePort {
    endpoints: Option<Arc<dyn AdmittedEndpoint>>,
    fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    saved_program: Option<SavedProgramLookup>,
    saved_program_readability: InventoryReadabilityLog,
    /// Present only when the Host supervises managed providers.
    managed_acp: Option<Arc<dyn ManagedNoticePort>>,
    codex_app_server: Arc<dyn ManagedNoticePort>,
    claude_peer: Arc<dyn ManagedNoticePort>,
}

impl CompositeManagedNoticePort {
    pub(crate) fn with_endpoints(mut self, endpoints: Arc<dyn AdmittedEndpoint>) -> Self {
        self.endpoints = Some(endpoints);
        self
    }

    pub(crate) fn with_fallback(
        mut self,
        fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    ) -> Self {
        self.fallback = fallback;
        self
    }

    pub(crate) fn with_saved_program(mut self, saved_program: SavedProgramLookup) -> Self {
        self.saved_program = Some(saved_program);
        self
    }

    pub(crate) fn new(
        managed_acp: Option<Arc<dyn ManagedNoticePort>>,
        codex_app_server: Arc<dyn ManagedNoticePort>,
        claude_peer: Arc<dyn ManagedNoticePort>,
    ) -> Self {
        Self {
            endpoints: None,
            fallback: None,
            saved_program: None,
            saved_program_readability: InventoryReadabilityLog::new("saved_session_program"),
            managed_acp,
            codex_app_server,
            claude_peer,
        }
    }

    async fn ask_tier(
        tier: &dyn ManagedNoticePort,
        target: &MailSessionRef,
    ) -> Option<Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        match tier.ready(target).await {
            Err(NoticeDeferred::NotOpen) => None,
            Ok(run) => Some(Ok(run)),
            Err(
                deferred @ (NoticeDeferred::UnprovedRecipient
                | NoticeDeferred::NoWayIn
                | NoticeDeferred::WaitingForApproval
                | NoticeDeferred::WaitingForSession
                | NoticeDeferred::RunChanged),
            ) => Some(Err(deferred)),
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
            if let Some(managed) = &self.managed_acp
                && let Some(outcome) = Self::ask_tier(managed.as_ref(), target).await
            {
                return outcome;
            }
            let program = match &self.saved_program {
                Some(lookup) => match lookup(target.clone()).await {
                    Ok(program) => {
                        self.saved_program_readability.record_readable();
                        program
                    }
                    Err(()) => {
                        self.saved_program_readability
                            .record_unreadable("saved_program_unreadable");
                        None
                    }
                },
                None => None,
            };
            let awake_tiers: &[&Arc<dyn ManagedNoticePort>] =
                match AwakeTierPlan::for_program(program) {
                    AwakeTierPlan::CodexOnly => &[&self.codex_app_server],
                    AwakeTierPlan::ClaudeOnly => &[&self.claude_peer],
                    AwakeTierPlan::Neither => &[],
                    AwakeTierPlan::CodexThenClaude => &[&self.codex_app_server, &self.claude_peer],
                };
            for tier in awake_tiers {
                if let Some(outcome) = Self::ask_tier(tier.as_ref(), target).await {
                    return outcome;
                }
            }
            let Some(endpoints) = &self.endpoints else {
                return Err(NoticeDeferred::NotOpen);
            };
            Err(
                switchboard_message_custody::handover_notice::after_routes_not_open(
                    endpoints.as_ref(),
                    target,
                )
                .await,
            )
        })
    }
}

#[cfg(test)]
#[path = "composite_notice_delivery_test.rs"]
mod tests;
