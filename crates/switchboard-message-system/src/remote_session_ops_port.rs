//! Registered Mac operations share the tracked remote-session lane.
use central_link_protocol::{LinkCallRefusal, MacCall, MacCallKind, MacCallReply};
use futures_util::future::BoxFuture;

pub(crate) const REMOTE_SESSION_CALLS: [MacCallKind; 5] = [
    MacCallKind::ControlSession,
    MacCallKind::PromptSession,
    MacCallKind::StagePromptPart,
    MacCallKind::ReadPromptPart,
    MacCallKind::DeliverRemotePromptOutcome,
];

pub trait RemoteSessionOpsPort: Send + Sync {
    fn execute(
        &self,
        call: MacCall,
        permit: Option<crate::CatchUpPermit>,
    ) -> BoxFuture<'_, Result<MacCallReply, LinkCallRefusal>>;
}
