//! A tier can decline ownership only before making a submission or reporting an outcome.
use futures_util::future::BoxFuture;
use provider_session_machines::native_scheduled_prompt::NativeRunFailureKind as Failure;
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome, StartFailureReason};

pub trait ScheduledPromptOutcomes: Send + Sync {
    /// After this point, silence cannot safely be treated as an unsent prompt.
    fn mark_submission_started(&self) {}
    fn report(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, ()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduledPromptTierOutcome {
    Handled,
    NotOwned,
}

pub trait ScheduledPromptTier: Send + Sync {
    fn try_execute<'a>(
        &'a self,
        session_id: &'a str,
        instruction: &'a str,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome>;
}

pub struct CompositeScheduledPromptRunner {
    tiers: Vec<Box<dyn ScheduledPromptTier>>,
}

impl CompositeScheduledPromptRunner {
    pub fn new(tiers: Vec<Box<dyn ScheduledPromptTier>>) -> Self {
        Self { tiers }
    }

    pub async fn execute(
        &self,
        session_id: &str,
        instruction: &str,
        reporter: &dyn ScheduledPromptOutcomes,
    ) {
        for tier in &self.tiers {
            if tier.try_execute(session_id, instruction, reporter).await
                == ScheduledPromptTierOutcome::Handled
            {
                return;
            }
        }
        report_unowned(reporter).await;
    }
}

pub(crate) async fn report_unowned(reporter: &dyn ScheduledPromptOutcomes) {
    reporter
        .report(ScheduleRunOutcome::StartFailed {
            reason: StartFailureReason::SessionGone,
        })
        .await;
}

pub(crate) fn native_failure_summary(kind: Failure) -> &'static str {
    match kind {
        Failure::TurnStopped => "The scheduled turn stopped before completing.",
        Failure::SessionEnded => {
            "The native Codex session ended before the scheduled turn completed."
        }
        Failure::ApprovalUnavailable => {
            "The scheduled turn needed an approval that this build cannot answer without an attached Codex client."
        }
        Failure::ApprovalUnanswered => {
            "The scheduled turn needed an approval that went unanswered."
        }
        Failure::ProtocolViolation => {
            "The native Codex session sent an unexpected message before the scheduled turn completed."
        }
    }
}
