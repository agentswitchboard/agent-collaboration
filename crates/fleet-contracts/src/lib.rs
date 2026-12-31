//! Shared vocabulary and interfaces for FleetRuntime features.
#![forbid(unsafe_code)]

pub mod approval_rpc;
mod central_observation;
mod client_id;
mod engine_attempts;
mod event_completion;
mod issuer_refusals;
mod legacy_units;
mod machine_connection;
mod machine_connection_refusal;
mod mail_delivery_ready;
pub mod mail_link;

/// The machines interested in a wake transition. A person creator has no single machine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeChange {
    pub wake_id: workspace_ids::WakeId,
    pub creator_machine: Option<workspace_ids::MachineId>,
    pub target_machine: workspace_ids::MachineId,
}

mod revision_failure;
#[cfg(test)]
mod session_lifecycle_rpc_test;
#[cfg(test)]
mod session_reply_pairs_test;
mod statement_refusal;
pub mod workspace_description;
mod workspace_directory;
mod workspace_rpc;

pub use central_link_protocol::session_lifecycle_rpc::{
    AuthorizeSessionReattachmentRpc, EndFleetSessionRpc, EndedSessionsSinceRpc, ReattachSessionRpc,
    RegisterFleetSessionRpc,
};
pub use central_observation::{
    ActorDisplayFailure, ActorDisplaySurface, ApprovalAnswerSaveCause, ApprovalDeliveryFaultKind,
    ApprovalEndingKind, ApprovalOfferKind, ApprovalOfferMissCause, ApprovalOfferStage,
    CentralObservation, StoredList, UnknownActorReason,
};
pub use client_id::ClientId;
pub use event_completion::{AlarmNotPublished, AlarmResult, EventCompletion};
pub use fleet_identity_protocol::{AttachmentGeneration, EnrollmentId, SessionTitle};
pub use issuer_refusals::{IssuerKeysUnavailable, IssuerSignatureRefusal};
pub use machine_connection::{
    EnrollmentInvalidation, LiveMachineConnection, MachineConnectionAttachment,
};
pub use machine_connection_refusal::MachineConnectionRefusal;
pub use revision_failure::AuthorizationRevisionFailure;
pub use statement_refusal::{FleetOrganizationStatementRefusal, StoredStatementRefusal};

pub use engine_attempts::{
    AttemptGuard, ControlGate, EngineSubject, FailureOutcome, ObservedControl, SubjectVersion,
};
pub use legacy_units::LegacyUnitOutcome;
pub use mail_delivery_ready::{MailClaimRetired, MailDeliveryReady};
pub use workspace_description::MAXIMUM_DESCRIPTION_BYTES;
pub use workspace_directory::{DirectoryWorkspace, WorkspaceDirectory, WorkspaceView};
pub use workspace_rpc::{
    ReadWorkspaceRequestStatus, RetainedWorkspaceStatus, RetainedWriteAnswer, WorkspaceRequest,
    WorkspaceResponse, WorkspaceServiceClient, WorkspaceServiceProtocol, WorkspaceServiceRpc,
    WorkspaceStatusFailure, dispatch_workspace_request,
};

mod organization_provisioning;
pub use organization_provisioning::*;
mod machine_token_claims;
pub use machine_token_claims::{MachinePrincipal, MachineTokenClaims};

mod stamp_failures;
pub use stamp_failures::{DigestFailure, ProvisionFailure};

mod stamp_values;
pub use stamp_values::{IssuerKeyId, OrganizationStatementDigest, StatementSeconds};

mod machine_login;
pub use machine_login::*;
