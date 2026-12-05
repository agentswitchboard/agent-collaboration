//! How a Central work-link refusal decides a Wake proof lookup: wait or definitive.

use switchboard_message_system::wake_tool_port::WakeToolRefusal;
use switchboard_message_system::{CentralWorkNextMove, CentralWorkRefusal, RegisteredWorkLink};

pub(crate) fn project_wake_link_refusal(
    refusal: CentralWorkRefusal,
) -> Result<Option<RegisteredWorkLink>, WakeToolRefusal> {
    match refusal.valid_move() {
        // A later Host run can still hand off the durable Wake after this run stops.
        CentralWorkNextMove::Wait | CentralWorkNextMove::NoneForThisRun => {
            Err(WakeToolRefusal::NoCentralLink)
        }
        CentralWorkNextMove::EnrollThisMac | CentralWorkNextMove::EnrollThisMacAgain => Ok(None),
    }
}
