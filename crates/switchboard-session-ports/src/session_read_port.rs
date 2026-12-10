//! The seams the Router's read service and its load owner implement and its servers call.

use std::future::Future;

use switchboard_session_calls::{
    FollowFrame, FollowRequest, InspectRequest, InspectResponse, LoadResponse, PageRequest,
    PageResponse, SearchRequest, SearchResponse, WaitingApprovalsRequest, WaitingApprovalsResponse,
};
use switchboard_session_payloads::{LoadQuery, LoadRequest};

use crate::guarded_release::GuardedReply;
use crate::read_principal::VerifiedReadPrincipal;

/// The frames of one follow call, in order. The last frame is always a `FollowFrame::End`.
pub trait FollowFrames: Send {
    /// The next frame, or `None` after the end frame was returned.
    fn next_frame(&mut self) -> impl Future<Output = Option<FollowFrame>> + Send;
}

/// The five session read calls. Every call names the verified caller; none starts or loads
/// a session.
pub trait SessionReadPort: Send + Sync {
    type Follow: FollowFrames;

    fn inspect(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
    ) -> impl Future<Output = InspectResponse> + Send;

    fn page(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
    ) -> impl Future<Output = PageResponse> + Send;

    fn follow(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> impl Future<Output = Self::Follow> + Send;

    fn search(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> impl Future<Output = SearchResponse> + Send;

    fn waiting_approvals(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
    ) -> impl Future<Output = WaitingApprovalsResponse> + Send;
}

/// The frames of one follow call as prepared replies, for a server that hands each over itself.
/// After a frame's barrier refuses, the server sends the frame's refusal and stops reading.
pub trait GuardedFollowFrames: Send {
    /// The next frame and its guard, or `None` after the end frame was returned.
    fn next_guarded_frame(
        &mut self,
    ) -> impl Future<Output = Option<GuardedReply<FollowFrame>>> + Send;
}

/// The five session read calls for a server that hands replies over itself: each reply comes
/// with the barrier of the exact authority it was admitted under (the queried workspaces only),
/// so the server's hand-over and the revocation check are one operation.
pub trait GuardedSessionReadPort: Send + Sync {
    type GuardedFollow: GuardedFollowFrames;

    fn inspect_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
    ) -> impl Future<Output = GuardedReply<InspectResponse>> + Send;

    fn page_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
    ) -> impl Future<Output = GuardedReply<PageResponse>> + Send;

    fn follow_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> impl Future<Output = Self::GuardedFollow> + Send;

    fn search_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> impl Future<Output = GuardedReply<SearchResponse>> + Send;

    fn waiting_approvals_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
    ) -> impl Future<Output = GuardedReply<WaitingApprovalsResponse>> + Send;
}

/// The admitted load of a saved session, under an operation ID the caller already holds.
pub trait SessionLoadPort: Send + Sync {
    fn load(
        &self,
        principal: &VerifiedReadPrincipal,
        request: LoadRequest,
    ) -> impl Future<Output = LoadResponse> + Send;

    fn load_query(
        &self,
        principal: &VerifiedReadPrincipal,
        request: LoadQuery,
    ) -> impl Future<Output = LoadResponse> + Send;
}
