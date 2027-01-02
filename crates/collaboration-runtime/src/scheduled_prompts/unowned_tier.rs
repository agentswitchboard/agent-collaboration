use super::*;
pub(super) struct AlwaysNotOwned;
impl ScheduledPromptTier for AlwaysNotOwned {
    fn try_execute<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(std::future::ready(ScheduledPromptTierOutcome::NotOwned))
    }
}
