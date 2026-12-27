//! The list projection carries lifecycle information without the offer.

use crate::{
    ApprovalRequestId, CentralSessionId, CentralTime, DestinationEnding, RequestKind,
    RequestStateView, RequestView, StandingEnding,
    approval_request_views::RequestViewFields,
    approval_wire_codec::{approval_wire_record, approval_wire_union},
};

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct RequestSummary {
    pub request_id: ApprovalRequestId,
    /// The provider session that raised the request.
    pub session_id: CentralSessionId,
    pub kind: RequestKind,
    pub state: ApprovalSummaryState,
    /// First saved time as an RFC 3339 CentralTime string.
    pub raised_at: CentralTime,
    /// Deadline as an RFC 3339 CentralTime string.
    pub deadline: CentralTime,
}
}

approval_wire_union! {
#[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ApprovalSummaryState {
    Waiting {},
    Ended { ending: ApprovalSummaryEnding },
}
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ApprovalSummaryEnding {
    Decided,
    Cancelled,
    TimedOut,
}

impl From<&RequestView> for RequestSummary {
    fn from(view: &RequestView) -> Self {
        let (kind, state) = match view.fields() {
            RequestViewFields::ProviderApproval { state, .. }
            | RequestViewFields::ToolRequest { state, .. } => (
                RequestKind::ProviderApproval,
                summarize_provider_state(state),
            ),
            RequestViewFields::ProviderQuestion { state, .. } => (
                RequestKind::ProviderQuestion,
                summarize_provider_state(state),
            ),
        };
        Self {
            request_id: view.request_id().clone(),
            session_id: view.session_id().clone(),
            kind,
            state,
            raised_at: view.window().raised_at(),
            deadline: view.window().deadline(),
        }
    }
}

fn summarize_provider_state<Answer, Cancellation>(
    state: &RequestStateView<Answer, Cancellation>,
) -> ApprovalSummaryState {
    let ending = match state {
        RequestStateView::Waiting { .. } => return ApprovalSummaryState::Waiting {},
        RequestStateView::Ended { ending, .. } => match ending {
            DestinationEnding::Giver { .. } => ApprovalSummaryEnding::Decided,
            DestinationEnding::Standing { ending } => match ending {
                StandingEnding::Decided { .. } => ApprovalSummaryEnding::Decided,
                StandingEnding::Cancelled { .. } => ApprovalSummaryEnding::Cancelled,
                StandingEnding::TimedOut {} => ApprovalSummaryEnding::TimedOut,
            },
        },
    };
    ApprovalSummaryState::Ended { ending }
}
