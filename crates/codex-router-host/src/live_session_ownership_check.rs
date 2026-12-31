//! Adapt the local pane service to the controller's ownership check.
use futures_util::future::BoxFuture;
pub use switchboard_harness_controller::external_provider_supervisor::terminal_ownership::{
    LiveSessionOwnership, LiveSessionOwnershipCheck, TerminalOwnership,
};
use switchboard_harness_controller::external_provider_supervisor::terminal_ownership::{
    TerminalPresence, TerminalPresencePort,
};
use switchboard_rex_delivery::{LiveTerminalPresence, registrar::RexServices};

pub(crate) struct RexTerminal(pub RexServices);

impl TerminalPresencePort for RexTerminal {
    fn presence<'a>(
        &'a self,
        session: &'a workspace_ids::SessionRef,
    ) -> BoxFuture<'a, TerminalPresence> {
        Box::pin(async move {
            match self.0.live_terminal_status(session).await {
                LiveTerminalPresence::Live => TerminalPresence::Live,
                LiveTerminalPresence::Unknown => TerminalPresence::Unknown,
                LiveTerminalPresence::Absent => TerminalPresence::Absent,
            }
        })
    }
}
