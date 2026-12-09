//! What the read service asks of the rest of the Router. The Host implements these over its
//! session registrations and approval custody; the read service owns neither.

use std::future::Future;
use std::pin::Pin;

use switchboard_session_log::SessionLogKey;
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::{ApprovalRequestId, AttachmentGeneration, SessionId};

/// One session this Router holds: where its log is, the attachment generation it is on now,
/// and whether an agent program runs it in this Router run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionDirectoryEntry {
    pub log_key: SessionLogKey,
    pub attachment_generation: AttachmentGeneration,
    pub running: bool,
}

impl SessionDirectoryEntry {
    /// The entry for a hub session: its log is keyed by the endpoint that holds it and the
    /// agent's session id, in the session log's one key form.
    #[must_use]
    pub fn for_hub_session(
        service_id: &str,
        endpoint_id: &str,
        session_id: &str,
        attachment_generation: AttachmentGeneration,
        running: bool,
    ) -> Self {
        Self {
            log_key: SessionLogKey::for_hub_session(service_id, endpoint_id, session_id),
            attachment_generation,
            running,
        }
    }
}

/// A directory lookup: it reads the Router's durable stores, never a copy kept on the side.
pub type DirectoryLookup<'call, Found> =
    Pin<Box<dyn Future<Output = Option<Found>> + Send + 'call>>;

/// The Router's own map from a session's read address to its log. Looking a session up never
/// loads or starts it.
pub trait ReadSessionDirectory: Send + Sync {
    /// The session with this provider session id on this Router, if it has one.
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry>;

    /// The provider session id and current attachment generation of the session whose log is
    /// `log_key`, for addressing a search hit.
    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)>;
}

/// Which approval a logged wait was for, told only to a destination of that approval. The log
/// keeps only the Router's private reference (R49); custody knows the request and who may
/// answer it.
pub trait ApprovalWaitDisclosure: Send + Sync {
    /// The approval `private_ref` names, when `principal` is one of its destinations.
    fn destination_request(
        &self,
        principal: &VerifiedReadPrincipal,
        private_ref: &str,
    ) -> Option<ApprovalRequestId>;
}
