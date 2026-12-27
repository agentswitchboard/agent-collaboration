use super::{CorrelationId, LinkCallRefusal, PersonFrame, PersonSocketAttachment, refusal};
use central_link_protocol::person_link_rpc::{
    FetchPersonInbox, ListThreadPosts, ListWorkspaceThreads, PostToThread, SendPersonDirectNudge,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;

/// The Board reads and writes and the private nudge a person may send over
/// their link, each addressed to the connection's own organization.
pub enum PersonBoardCall {
    ListWorkspaceThreads(Envelope<OrganizationId, ListWorkspaceThreads>),
    ListThreadPosts(Envelope<OrganizationId, ListThreadPosts>),
    PostToThread(Envelope<OrganizationId, PostToThread>),
    FetchPersonInbox(Envelope<OrganizationId, FetchPersonInbox>),
    SendPersonDirectNudge(Envelope<OrganizationId, SendPersonDirectNudge>),
}

impl PersonBoardCall {
    #[must_use]
    pub fn target(&self) -> &OrganizationId {
        match self {
            Self::ListWorkspaceThreads(request) => &request.target,
            Self::ListThreadPosts(request) => &request.target,
            Self::PostToThread(request) => &request.target,
            Self::FetchPersonInbox(request) => &request.target,
            Self::SendPersonDirectNudge(request) => &request.target,
        }
    }
}

/// Another organization is the only refusal before the floors are read.
pub(super) fn board(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    call: PersonBoardCall,
) -> PersonFrame {
    if call.target() != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    PersonFrame::Board { correlation, call }
}
