use super::*;
#[tokio::test]
async fn register_answer_after_the_caller_deadline_keeps_the_child() {
    Box::pin(run(Scenario::LateFork)).await
}
#[tokio::test]
async fn archive_reopens_after_erasure_and_retries_without_a_second_end() {
    Box::pin(run_driver(DriverScenario::InterruptedArchive)).await
}
#[tokio::test]
async fn agent_close_refusal_does_not_undo_a_saved_close() {
    Box::pin(run_driver(DriverScenario::RefuseClose)).await
}
#[tokio::test]
async fn whole_fork_registers_once_and_the_child_takes_a_prompt() {
    for transcript in [None, Some("post-clear")] {
        Box::pin(run_driver(DriverScenario::Fork { transcript })).await;
    }
}
#[tokio::test]
async fn close_then_archive_preserves_read_only_history() {
    Box::pin(run_driver(DriverScenario::Archive)).await
}

pub(super) fn run(scenario: Scenario) -> impl Future<Output = ()> {
    run_driver(DriverScenario::Case(scenario))
}
