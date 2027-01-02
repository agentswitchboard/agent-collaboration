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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalPresence {
    Live,
    Absent,
    Unknown,
}

pub trait TerminalPresencePort: Send + Sync {
    fn presence<'a>(
        &'a self,
        session: &'a workspace_ids::SessionRef,
    ) -> futures_util::future::BoxFuture<'a, TerminalPresence>;
}

pub struct TerminalOwnership {
    pub peer: std::sync::Arc<dyn LiveSessionOwnershipCheck>,
    pub terminal: std::sync::OnceLock<(
        workspace_ids::MachineId,
        std::sync::Arc<dyn TerminalPresencePort>,
    )>,
}

impl LiveSessionOwnershipCheck for TerminalOwnership {
    fn check<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async move {
            use collaboration_contracts::DeliveryContractError::ClientOperation;
            if let Some((machine, terminal)) = self.terminal.get() {
                let session = workspace_ids::SessionRef {
                    machine_id: machine.clone(),
                    session_id: String::from(target.session_id.clone())
                        .parse()
                        .map_err(|_| ClientOperation)?,
                };
                match terminal.presence(&session).await {
                    TerminalPresence::Live => return Ok(LiveSessionOwnership::LiveWritable),
                    TerminalPresence::Unknown => return Err(ClientOperation),
                    TerminalPresence::Absent => {}
                }
            }
            self.peer.check(target).await
        })
    }
}
