//! Route one session lifecycle call to its owning organization (D57).

use fleet_identity_protocol::{
    AuthorizeReattachmentReplyContext, AuthorizeSessionReattachment,
    AuthorizeSessionReattachmentReply, CheckedAuthorizeReattachmentReply, CheckedReattachReply,
    CheckedRegisterReply, EndFleetSession, EndFleetSessionReply, EndReplyContext,
    EndSessionOutcome, EndedSessionsPage, EndedSessionsSince, OrganizationId, ReattachReplyContext,
    ReattachReplyMismatch, ReattachSession, ReattachSessionReply, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterReplyContext, SessionReplyMismatch, UpdateSessionTitle,
    UpdateSessionTitleReply,
};
use fleet_rpc::{CorrelatedRpc, IndependentReplyRpc, Rpc};

/// Use the correlated exchange and dispatch to check caller-dependent replies.
///
/// ```compile_fail,E0277
/// use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<RegisterFleetSessionRpc>();
/// ```
/// A Router sends one `Initial` register per launched session and never
/// retries an uncertain one: it ends that address instead. After a restart a
/// still-launched session is registered again with `CrashRecovery`.
///
/// An AuthorityLapsed call refusal is advisory. The typed link close and the
/// next sign-in refresh determine the enrollment's ending and cause.
pub struct RegisterFleetSessionRpc;

impl Rpc for RegisterFleetSessionRpc {
    type Target = OrganizationId;
    type Request = RegisterFleetSession;
    type Reply = RegisterFleetSessionReply;
}

impl CorrelatedRpc for RegisterFleetSessionRpc {
    type ReplyContext = RegisterReplyContext;
    type CheckedReply = CheckedRegisterReply;
    type InvalidReply = SessionReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        RegisterReplyContext::from_request(request)
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

/// Use the correlated exchange and dispatch to check target-dependent replies.
///
/// ```compile_fail,E0277
/// use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<EndFleetSessionRpc>();
/// ```
/// Repeat End with the same target. The current session state determines the
/// reply, including the retained settlement for an already ended session.
/// An end for an address central never registered writes nothing.
///
/// An AuthorityLapsed call refusal is advisory. The typed link close and the
/// next sign-in refresh determine the enrollment's ending and cause.
pub struct EndFleetSessionRpc;

impl Rpc for EndFleetSessionRpc {
    type Target = OrganizationId;
    type Request = EndFleetSession;
    type Reply = EndFleetSessionReply;
}

impl CorrelatedRpc for EndFleetSessionRpc {
    type ReplyContext = EndReplyContext;
    type CheckedReply = EndSessionOutcome;
    type InvalidReply = SessionReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        EndReplyContext::from_request(request)
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

/// Which of this machine's sessions central has ended since a time. A read:
/// repeating it changes nothing. A page holds at most the asked limit and
/// whatever fits [`ENDED_SESSIONS_PAGE_BYTES`], continuing with `next`.
pub struct EndedSessionsSinceRpc;

/// The encoded size an ended-sessions page may take: the link's outbound
/// frame budget, less room for the reply frame around the page.
pub const ENDED_SESSIONS_PAGE_BYTES: usize = crate::LINK_MAX_EGRESS_TEXT_BYTES - 4096;

impl Rpc for EndedSessionsSinceRpc {
    type Target = OrganizationId;
    type Request = EndedSessionsSince;
    type Reply = EndedSessionsPage;
}

impl IndependentReplyRpc for EndedSessionsSinceRpc {}

/// A Router's ordered update of one of its sessions' titles (R57). Repeating
/// an applied update answers `StaleTitleSeq` with the stored number and changes
/// nothing.
pub struct UpdateSessionTitleRpc;

impl Rpc for UpdateSessionTitleRpc {
    type Target = OrganizationId;
    type Request = UpdateSessionTitle;
    type Reply = UpdateSessionTitleReply;
}

impl IndependentReplyRpc for UpdateSessionTitleRpc {}

pub struct PromoteEphemeralSessionRpc;
impl Rpc for PromoteEphemeralSessionRpc {
    type Target = OrganizationId;
    type Request = fleet_identity_protocol::PromoteEphemeralSession;
    type Reply = fleet_identity_protocol::PromoteEphemeralSessionReply;
}
impl IndependentReplyRpc for PromoteEphemeralSessionRpc {}

/// Signed person-link call from an Organization Owner authorizing one scoped,
/// single-use reattachment of a non-terminal Central session (D111 Option A).
pub struct AuthorizeSessionReattachmentRpc;

impl Rpc for AuthorizeSessionReattachmentRpc {
    type Target = OrganizationId;
    type Request = AuthorizeSessionReattachment;
    type Reply = AuthorizeSessionReattachmentReply;
}

impl CorrelatedRpc for AuthorizeSessionReattachmentRpc {
    type ReplyContext = AuthorizeReattachmentReplyContext;
    type CheckedReply = CheckedAuthorizeReattachmentReply;
    type InvalidReply = ReattachReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        AuthorizeReattachmentReplyContext::from_request(request)
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

/// Machine-link call from the authorized target machine claiming one scoped
/// reattachment authorization and receiving the replacement `SessionSecret`.
pub struct ReattachSessionRpc;

impl Rpc for ReattachSessionRpc {
    type Target = OrganizationId;
    type Request = ReattachSession;
    type Reply = ReattachSessionReply;
}

impl CorrelatedRpc for ReattachSessionRpc {
    type ReplyContext = ReattachReplyContext;
    type CheckedReply = CheckedReattachReply;
    type InvalidReply = ReattachReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        ReattachReplyContext::from_request(request)
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

pub struct CheckSessionStartEligibilityRpc;
impl Rpc for CheckSessionStartEligibilityRpc {
    type Target = OrganizationId;
    type Request = fleet_identity_protocol::CheckSessionStartEligibility;
    type Reply = fleet_identity_protocol::SessionStartEligibility;
}
impl CorrelatedRpc for CheckSessionStartEligibilityRpc {
    type ReplyContext = (workspace_ids::WorkspaceId, Option<[u8; 32]>);
    type CheckedReply = Self::Reply;
    type InvalidReply = SessionReplyMismatch;
    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        (request.workspace_id.clone(), request.binding().ok())
    }
    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        if let fleet_identity_protocol::SessionStartEligibility::Eligible {
            workspace_id,
            binding,
        } = &reply
            && (workspace_id != &context.0 || Some(*binding) != context.1)
        {
            return Err(SessionReplyMismatch::StartBinding);
        }
        Ok(reply)
    }
    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

pub struct CloseSessionRpc;
impl Rpc for CloseSessionRpc {
    type Target = OrganizationId;
    type Request = fleet_identity_protocol::CloseFleetSession;
    type Reply = fleet_identity_protocol::CloseFleetSessionReply;
}
impl CorrelatedRpc for CloseSessionRpc {
    type ReplyContext = fleet_identity_protocol::CloseReplyContext;
    type CheckedReply = fleet_identity_protocol::CloseSessionOutcome;
    type InvalidReply = SessionReplyMismatch;
    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        Self::ReplyContext::from_request(request)
    }
    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }
    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

pub struct ReopenSessionRpc;
impl Rpc for ReopenSessionRpc {
    type Target = OrganizationId;
    type Request = fleet_identity_protocol::ReopenFleetSession;
    type Reply = fleet_identity_protocol::ReopenFleetSessionReply;
}
impl CorrelatedRpc for ReopenSessionRpc {
    type ReplyContext = fleet_identity_protocol::ReopenReplyContext;
    type CheckedReply = fleet_identity_protocol::ReopenSessionOutcome;
    type InvalidReply = SessionReplyMismatch;
    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        Self::ReplyContext::from_request(request)
    }
    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }
    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

pub struct ListClosedMachineSessionsRpc;
impl Rpc for ListClosedMachineSessionsRpc {
    type Target = OrganizationId;
    type Request = fleet_identity_protocol::ClosedMachineSessions;
    type Reply = fleet_identity_protocol::ClosedMachineSessionsPage;
}
impl IndependentReplyRpc for ListClosedMachineSessionsRpc {}

#[cfg(test)]
#[path = "session_lifecycle_rpc_test.rs"]
mod tests;
