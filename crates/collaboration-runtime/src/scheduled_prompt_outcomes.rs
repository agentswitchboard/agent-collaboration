//! A tier can decline ownership only before making a submission or reporting an outcome.
use futures_util::future::BoxFuture;
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome, StartFailureReason};

pub trait ScheduledPromptOutcomes: Send + Sync {
    fn captures_summary(&self) -> bool {
        false
    }
    /// After this point, silence cannot safely be treated as an unsent prompt.
    fn mark_submission_started(&self) {}
    fn observe_target(&self, _endpoint: String, _turn: Option<String>) {}
    fn report(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, ()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduledPromptTierOutcome {
    Handled,
    NotOwned,
}

pub trait ScheduledPromptTier: Send + Sync {
    fn recover_codex<'a>(
        &'a self,
        _session: &'a str,
        _turn: &'a str,
        _deadline: Option<i64>,
        _reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(std::future::ready(ScheduledPromptTierOutcome::NotOwned))
    }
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

    pub async fn recover_codex(
        &self,
        session: &str,
        turn: &str,
        deadline: Option<i64>,
        reporter: &dyn ScheduledPromptOutcomes,
    ) {
        for tier in &self.tiers {
            if tier.recover_codex(session, turn, deadline, reporter).await
                == ScheduledPromptTierOutcome::Handled
            {
                return;
            }
        }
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
