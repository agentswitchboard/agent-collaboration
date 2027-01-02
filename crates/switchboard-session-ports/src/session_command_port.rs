//! The seam the Router's command owner implements and its servers call (M19, M21). Every call
//! names the verified caller; who may drive is checked against that caller, never against a
//! name written in the request (R70).

use std::future::Future;
use switchboard_session_calls::session_account as account;

use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, BodyRangeResponse,
    CancelStageRequest, CommandRequest, CommandResponse, FinalizeStageRequest,
    RequestStatusRequest, RequestStatusResponse, StageResponse,
};

use crate::read_principal::VerifiedReadPrincipal;

/// The command calls of one Router. A caller who may not drive a session, or may not see it,
/// gets the one generic refusal and nothing is written to the session's log.
pub trait SessionCommandPort: Send + Sync {
    fn account_options(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountOptionsRequest,
    ) -> impl Future<Output = crate::GuardedReply<account::SessionAccountOptionsResponse>> + Send;

    fn switch_account(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountSwitchRequest,
    ) -> impl Future<Output = crate::GuardedReply<account::SessionAccountSwitchResponse>> + Send;

    /// A prompt, steer, queue change, interrupt, rename or fork.
    fn submit_command(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> impl Future<Output = CommandResponse> + Send;

    /// Begin a prompt sent in pieces: "staging", never "received".
    fn begin_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BeginStageRequest,
    ) -> impl Future<Output = StageResponse> + Send;

    fn append_stage_piece(
        &self,
        principal: &VerifiedReadPrincipal,
        request: AppendStagePieceRequest,
    ) -> impl Future<Output = StageResponse> + Send;

    /// Verify, flush the body, then write the receipt.
    fn finalize_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FinalizeStageRequest,
    ) -> impl Future<Output = CommandResponse> + Send;

    fn cancel_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CancelStageRequest,
    ) -> impl Future<Output = StageResponse> + Send;

    /// "What happened to request X?" Never starts, queues, resumes or sends anything (R63).
    fn query_request_status(
        &self,
        principal: &VerifiedReadPrincipal,
        request: RequestStatusRequest,
    ) -> impl Future<Output = RequestStatusResponse> + Send;

    /// A range of a body kept by reference, for a reader who may read the session (R79).
    fn read_body_range(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BodyRangeRequest,
    ) -> impl Future<Output = BodyRangeResponse> + Send;
}
