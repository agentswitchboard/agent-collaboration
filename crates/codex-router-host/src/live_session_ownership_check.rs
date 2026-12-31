//! Provider load veto for a session currently owned by another live client.
use collaboration_contracts::DeliveryFuture;
use collaboration_protocol::SessionRef;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveSessionOwnership {
    NotLive,
    LiveWritable,
    LiveUnsupported,
}

pub trait LiveSessionOwnershipCheck: Send + Sync {
    fn check<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership>;
}

pub(crate) struct TerminalOwnership {
    pub(crate) peer: std::sync::Arc<dyn LiveSessionOwnershipCheck>,
    pub(crate) rex: std::sync::OnceLock<(
        workspace_ids::MachineId,
        switchboard_rex_delivery::registrar::RexServices,
    )>,
}

impl LiveSessionOwnershipCheck for TerminalOwnership {
    fn check<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async move {
            use collaboration_contracts::DeliveryContractError::ClientOperation;
            use switchboard_rex_delivery::LiveTerminalPresence;
            if let Some((machine, rex)) = self.rex.get() {
                let session = workspace_ids::SessionRef {
                    machine_id: machine.clone(),
                    session_id: String::from(target.session_id.clone())
                        .parse()
                        .map_err(|_| ClientOperation)?,
                };
                match rex.live_terminal_status(&session).await {
                    LiveTerminalPresence::Live => return Ok(LiveSessionOwnership::LiveWritable),
                    LiveTerminalPresence::Unknown => return Err(ClientOperation),
                    LiveTerminalPresence::Absent => {}
                }
            }
            self.peer.check(target).await
        })
    }
}
