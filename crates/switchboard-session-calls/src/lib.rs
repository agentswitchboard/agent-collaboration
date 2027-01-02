//! Private call, reply, ending and position types for the session read calls: inspect, page,
//! follow, search and waiting approvals, beside the admitted load; and the M4 command calls
//! that drive a session (prompt, steer, queue, interrupt, rename, fork, staged prompts, the
//! status question and the body range read).

mod body_range_call;
mod command_call;
mod command_reply;
mod follow_call;
mod frame_ordinal;
mod inspect_call;
mod object_reader;
mod page_call;
mod position_number;
mod read_contract_version;
mod read_endings;
mod search_call;
pub mod session_account;
pub mod session_client;
mod session_position;
#[path = "side_sessions/side_fork.rs"]
pub mod side_fork;
pub mod side_question;
mod staged_prompt_call;
mod waiting_approvals_call;

pub use body_range_call::{
    BODY_RANGE_MAX_BYTES, BodyRangeBody, BodyRangeRequest, BodyRangeResponse,
};
pub use command_call::{
    CommandAction, CommandRequest, ExpectedIdleState, INLINE_PROMPT_MAX_BYTES, PromptPart,
    PromptSettings,
};
pub use command_reply::{
    CommandEnding, CommandNextMove, CommandResponse, ForkedSession, PulledBackPart, QueueChange,
    RequestStanding, RequestStatusOutcome, RequestStatusRequest, RequestStatusResponse,
    StageEndReason,
};
pub use follow_call::{FollowEnd, FollowFrame, FollowRequest, FollowStart};
pub use frame_ordinal::{FrameOrdinal, FrameOrdinalError, FrameOrdinalExhausted};
pub use inspect_call::{InspectBody, InspectRequest, InspectResponse, SessionReadiness};
pub use page_call::{
    HitMatch, PageBody, PageBodyError, PageEdge, PageRequest, PageResponse, PageSelector,
    SearchHitRef,
};
pub use position_number::{DecimalPositionError, HistoryEpoch, IssuedPosition};
pub use read_contract_version::{ReadContractVersion, ReadContractVersionError};
pub use read_endings::{
    AuthorizedSessionEnding, MachineReadEnding, SessionCallResponse, SessionReadEnding,
    SessionTargetError, StartAgainReason, UnavailableReason, WaitingPromptState,
    WaitingPromptSummary,
};
pub use search_call::{
    SearchBody, SearchHit, SearchMatchedField, SearchNext, SearchRequest, SearchResponse,
    SearchSelector, SearchWords, SearchWordsError,
};
pub use session_position::SessionPosition;
pub use staged_prompt_call::{
    AppendStagePieceRequest, BeginStageRequest, CancelStageRequest, FinalizeStageRequest,
    FinalizeStageResponse, STAGE_PIECE_MAX_BYTES, StageResponse, StagedVerb,
};
pub use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode};
pub use waiting_approvals_call::{
    AuthorityWaitingList, ObservedWait, ObservedWaitRequest, WaitingApprovalsBody,
    WaitingApprovalsRequest, WaitingApprovalsResponse,
};

/// The reply to a load request or load query.
pub type LoadResponse = SessionCallResponse<switchboard_session_payloads::LoadBody>;

use object_reader::deserialize_object;
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::{RouterRunId, SessionRef};

/// An exact position made by the issuing Router for a session, Router run and history epoch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Continuation {
    pub target: SessionRef,
    pub router_run_id: RouterRunId,
    pub history_epoch: HistoryEpoch,
    pub after: IssuedPosition,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContinuationFields {
    #[serde(deserialize_with = "deserialize_object")]
    target: SessionRef,
    router_run_id: RouterRunId,
    history_epoch: HistoryEpoch,
    after: IssuedPosition,
}

impl<'de> Deserialize<'de> for Continuation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let ContinuationFields {
            target,
            router_run_id,
            history_epoch,
            after,
        } = deserialize_object(deserializer)?;
        Ok(Self {
            target,
            router_run_id,
            history_epoch,
            after,
        })
    }
}

/// The caller's choice to start a new watch or resume at a position obtained from the Router.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WatchStart {
    Fresh {
        #[serde(deserialize_with = "deserialize_object")]
        target: SessionRef,
    },
    Resume {
        position: Continuation,
    },
}
