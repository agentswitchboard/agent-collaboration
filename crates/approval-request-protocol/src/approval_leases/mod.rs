//! Central owns the grant and hard deadline. Each activation belongs to one Router run.
use crate::{
    CentralTime, RunRefusal,
    approval_wire_codec::{approval_wire_record, approval_wire_union},
};
use workspace_ids::{
    ApprovalGrantLeaseId, CentralSessionId, PersonId, RequestId, RouterRunId, WorkspaceId,
};

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ApprovalLeaseDurationPreset {
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "8h")]
    EightHours,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ApprovalLeaseState {
    PendingActivation,
    Active,
    Expired,
    Revoked,
    TargetEnded,
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ApprovalLeaseEndedReason {
    HardExpiry,
    RouterExpired,
    RevokedByPerson,
    AuthorityStandingChanged,
    TargetSessionEnded,
    RouterRunRetired,
}

impl ApprovalLeaseDurationPreset {
    #[must_use]
    pub const fn duration_ms(self) -> i64 {
        match self {
            Self::OneHour => 3_600_000,
            Self::EightHours => 28_800_000,
            Self::TwentyFourHours => 86_400_000,
        }
    }
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ApprovalLeaseTarget {
    TopSession { workspace_id: WorkspaceId, session_id: CentralSessionId },
    WorkspaceRoot { workspace_id: WorkspaceId },
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct ApprovalLeaseView {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub workspace_id: WorkspaceId,
    pub target: ApprovalLeaseTarget,
    pub issuer_person_id: PersonId,
    pub duration_preset: ApprovalLeaseDurationPreset,
    pub granted_at: CentralTime,
    pub hard_expires_at: CentralTime,
    pub state: ApprovalLeaseState,
    pub ended_at: Option<CentralTime>,
    pub ended_reason: Option<ApprovalLeaseEndedReason>,
    pub armed_run_count: u16,
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct GrantApprovalLeaseRequest {
    pub target: ApprovalLeaseTarget,
    pub duration_preset: ApprovalLeaseDurationPreset,
    pub operation_id: RequestId,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum GrantApprovalLeaseReply {
    Granted { lease: ApprovalLeaseView },
    ActiveLeaseExists { existing_lease_id: ApprovalGrantLeaseId },
    TargetNotEligible {},
    NotPermitted {},
    OperationConflict {},
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct RevokeApprovalLeaseRequest {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub operation_id: RequestId,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum RevokeApprovalLeaseReply {
    Revoked { lease: ApprovalLeaseView },
    AlreadyEnded { lease: ApprovalLeaseView },
    NotVisible {},
    NotPermitted {},
    OperationConflict {},
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ListApprovalLeasesReply {
    Page { items: Vec<ApprovalLeaseView>, next: Option<ApprovalGrantLeaseId> },
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct ActivateApprovalLeaseRequest {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub router_run: RouterRunId,
    pub remaining_ms: u64,
    pub hard_expires_at: CentralTime,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ActivateApprovalLeaseReply {
    Accepted {},
    HolderNotReady {},
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct ActivateApprovalLeaseAckRequest {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub router_run: RouterRunId,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ActivateApprovalLeaseAckReply {
    Armed {},
    AlreadyEnded {},
    AuthorityRefused { refusal: RunRefusal },
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct ClearApprovalLeaseRequest {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub router_run: RouterRunId,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ClearApprovalLeaseReply {
    Cleared {},
    HolderNotReady {},
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct ExpireApprovalLeaseRequest {
    pub approval_grant_lease_id: ApprovalGrantLeaseId,
    pub router_run: RouterRunId,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ExpireApprovalLeaseReply {
    Expired {},
    AlreadyEnded {},
    WrongRun {},
    AuthorityRefused { refusal: RunRefusal },
}
}
