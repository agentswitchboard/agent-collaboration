//! Schema projection types and compile-time exhaustiveness guards for the Mac
//! `ToRouter` vocabulary snapshot (Check C.1).

#![deny(clippy::wildcard_enum_match_arm)]

use fleet_identity_protocol::AttachmentGeneration;
use fleet_rpc::{Envelope, Rpc};
use workspace_ids::MachineId;
use workspace_model::{ResolvedSender, Timestamp};

use crate::{
    CentralCallReply, CorrelationId, DataFrame, DeliveryMessage, MacCall, ReceiptResult,
    ReplyPayload, RequestStatusAnswer, TimeLeft, TokenRenewalResult, TypedCallResult,
    approval_rpc::{
        ApprovalNoticeRpc, DecideApprovalAsSessionRpc, DeliverEndingRpc,
        ListApprovalsForSessionRpc, PassOnApprovalForSessionRpc, RaiseApprovalRpc,
        ReadApprovalForSessionRpc, RegisterRunRpc, StopApprovalRpc,
    },
    harness_accounts_mac_rpc::{
        ApplyMachineProfilePolicyRpc, BeginMachineOnboardingRpc, CancelMachineOnboardingRpc,
        PublishMachineHarnessSnapshotRpc, RegisterMachineHandoffKeyRpc,
        ReportMachineOnboardingChallengeRpc, ReportWorkspaceExtensionProjectionRpc,
        SettleMachineOnboardingCeremonyRpc, SubmitMachineOnboardingEnvelopeRpc,
        SyncWorkspaceExtensionsRpc,
    },
    keep_warm_rpc::KeepWarmCommandRpc,
    machine_workspaces_rpc::ReadMachineWorkspacesRpc,
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaitsRpc},
    schedule_rpc::{
        ReportScheduleRunOutcomeRpc, ScheduleCommandRpc, ScheduleRunTarget, StartScheduleRun,
    },
    session_action_approval_rpc::{SessionActionApprovalRpc, SessionAdmissionApprovedRpc},
    session_create_rpc::{CreateSessionRpc, ExecuteCreateSessionRpc},
    session_lifecycle_rpc::{
        CheckSessionStartEligibilityRpc, CloseSessionRpc, EndFleetSessionRpc,
        EndedSessionsSinceRpc, ListClosedMachineSessionsRpc, ReattachSessionRpc,
        RegisterFleetSessionRpc, ReopenSessionRpc, UpdateSessionTitleRpc,
    },
    session_remote_ops_rpc::{
        ControlRemoteSessionRpc, ControlSessionRpc, DeliverRemotePromptOutcomeRpc,
        ListWorkspaceSessionsRpc, PromptRemoteSessionRpc, PromptSessionRpc,
        ReadMachineSessionControlStateRpc, ReadPromptPartRpc, ReadRemotePromptPartRpc,
        ReportRemotePromptOutcomeRpc, StagePromptPartRpc, StageRemotePromptPartRpc,
    },
    ticket_authority_feed::{
        RevocationPush, RevocationSyncChunk, RevocationSyncReady, TicketAuthorityRefused,
    },
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc},
};

#[expect(dead_code, reason = "schema projection for Mac-bound ToRouter frames")]
#[derive(schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum MacToRouterFrame {
    Welcome {
        machine_id: MachineId,
        central_time: Timestamp,
        effective_expires_at: Timestamp,
    },
    Reply {
        correlation_id: CorrelationId,
        result: Box<ReplyPayload>,
    },
    RequestStatusReply {
        correlation_id: CorrelationId,
        result: Box<RequestStatusAnswer>,
    },
    Deliver {
        message: Box<DeliveryMessage>,
        sender: ResolvedSender,
        #[serde(skip_serializing_if = "Option::is_none")]
        time_left: Option<TimeLeft>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_generation: Option<AttachmentGeneration>,
    },
    ReceiptResults {
        correlation_id: CorrelationId,
        results: Vec<ReceiptResult>,
    },
    CentralCallReply {
        correlation_id: CorrelationId,
        result: Box<TypedCallResult<MacCentralCallReply>>,
    },
    CallMac {
        correlation_id: CorrelationId,
        request: Box<MacProductionCall>,
    },
    MachineTokenRenewal {
        correlation_id: CorrelationId,
        result: TokenRenewalResult,
    },
    TicketAuthorityRefused(TicketAuthorityRefused),
    RevocationSyncChunk(RevocationSyncChunk),
    RevocationPush(RevocationPush),
    RevocationSyncReady(RevocationSyncReady),
}

#[expect(
    dead_code,
    reason = "schema projection for Mac-bound CentralCallReply variants"
)]
#[derive(schemars::JsonSchema)]
#[serde(tag = "call", content = "envelope", deny_unknown_fields)]
pub(super) enum MacCentralCallReply {
    #[serde(rename = "listWorkspaceSessions")]
    ListWorkspaceSessions(
        Envelope<
            <ListWorkspaceSessionsRpc as Rpc>::Target,
            <ListWorkspaceSessionsRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "controlRemoteSession")]
    ControlRemoteSession(
        Envelope<<ControlRemoteSessionRpc as Rpc>::Target, <ControlRemoteSessionRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "readMachineSessionControlState")]
    ReadMachineSessionControlState(
        Envelope<
            <ReadMachineSessionControlStateRpc as Rpc>::Target,
            <ReadMachineSessionControlStateRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "stageRemotePromptPart")]
    StageRemotePromptPart(
        Envelope<
            <StageRemotePromptPartRpc as Rpc>::Target,
            <StageRemotePromptPartRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "promptRemoteSession")]
    PromptRemoteSession(
        Envelope<<PromptRemoteSessionRpc as Rpc>::Target, <PromptRemoteSessionRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "readRemotePromptPart")]
    ReadRemotePromptPart(
        Envelope<<ReadRemotePromptPartRpc as Rpc>::Target, <ReadRemotePromptPartRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "reportRemotePromptOutcome")]
    ReportRemotePromptOutcome(
        Envelope<
            <ReportRemotePromptOutcomeRpc as Rpc>::Target,
            <ReportRemotePromptOutcomeRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "registerRun")]
    RegisterRun(Envelope<<RegisterRunRpc as Rpc>::Target, <RegisterRunRpc as Rpc>::Reply>),
    #[serde(rename = "raise")]
    Raise(Envelope<<RaiseApprovalRpc as Rpc>::Target, <RaiseApprovalRpc as Rpc>::Reply>),
    #[serde(rename = "stop")]
    Stop(Envelope<<StopApprovalRpc as Rpc>::Target, <StopApprovalRpc as Rpc>::Reply>),
    #[serde(rename = "listApprovalsForSession")]
    ListApprovalsForSession(
        Envelope<
            <ListApprovalsForSessionRpc as Rpc>::Target,
            <ListApprovalsForSessionRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "readApprovalForSession")]
    ReadApprovalForSession(
        Envelope<
            <ReadApprovalForSessionRpc as Rpc>::Target,
            <ReadApprovalForSessionRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "decideApprovalAsSession")]
    DecideApprovalAsSession(
        Envelope<
            <DecideApprovalAsSessionRpc as Rpc>::Target,
            <DecideApprovalAsSessionRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "passOnApproval")]
    PassOnApproval(
        Envelope<
            <PassOnApprovalForSessionRpc as Rpc>::Target,
            <PassOnApprovalForSessionRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "readMachineWorkspaces")]
    ReadMachineWorkspaces(
        Envelope<
            <ReadMachineWorkspacesRpc as Rpc>::Target,
            <ReadMachineWorkspacesRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "checkSessionStartEligibility")]
    CheckSessionStartEligibility(
        Envelope<
            <CheckSessionStartEligibilityRpc as Rpc>::Target,
            <CheckSessionStartEligibilityRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "registerFleetSession")]
    RegisterFleetSession(
        Envelope<<RegisterFleetSessionRpc as Rpc>::Target, <RegisterFleetSessionRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "closeSession")]
    CloseSession(Envelope<<CloseSessionRpc as Rpc>::Target, <CloseSessionRpc as Rpc>::Reply>),
    #[serde(rename = "reopenSession")]
    ReopenSession(Envelope<<ReopenSessionRpc as Rpc>::Target, <ReopenSessionRpc as Rpc>::Reply>),
    #[serde(rename = "listClosedMachineSessions")]
    ListClosedMachineSessions(
        Envelope<
            <ListClosedMachineSessionsRpc as Rpc>::Target,
            <ListClosedMachineSessionsRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "endFleetSession")]
    EndFleetSession(
        Envelope<<EndFleetSessionRpc as Rpc>::Target, <EndFleetSessionRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "endedSessionsSince")]
    EndedSessionsSince(
        Envelope<<EndedSessionsSinceRpc as Rpc>::Target, <EndedSessionsSinceRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "updateSessionTitle")]
    UpdateSessionTitle(
        Envelope<<UpdateSessionTitleRpc as Rpc>::Target, <UpdateSessionTitleRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "createSession")]
    CreateSession(Envelope<<CreateSessionRpc as Rpc>::Target, <CreateSessionRpc as Rpc>::Reply>),
    #[serde(rename = "reattachSession")]
    ReattachSession(
        Envelope<<ReattachSessionRpc as Rpc>::Target, <ReattachSessionRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "reportMessageWaits")]
    ReportMessageWaits(
        Envelope<<ReportMessageWaitsRpc as Rpc>::Target, <ReportMessageWaitsRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "messageStatusDetail")]
    MessageStatusDetail(
        Envelope<<MessageStatusDetailRpc as Rpc>::Target, <MessageStatusDetailRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "wakeCommand")]
    WakeCommand(Envelope<<WakeCommandRpc as Rpc>::Target, <WakeCommandRpc as Rpc>::Reply>),
    #[serde(rename = "scheduleCommand")]
    ScheduleCommand(
        Envelope<<ScheduleCommandRpc as Rpc>::Target, <ScheduleCommandRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "reportScheduleRunOutcome")]
    ReportScheduleRunOutcome(
        Envelope<
            <ReportScheduleRunOutcomeRpc as Rpc>::Target,
            <ReportScheduleRunOutcomeRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "waitWakeFirstFire")]
    WaitWakeFirstFire(
        Envelope<<WaitWakeFirstFireRpc as Rpc>::Target, <WaitWakeFirstFireRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "keepWarmCommand")]
    KeepWarmCommand(
        Envelope<<KeepWarmCommandRpc as Rpc>::Target, <KeepWarmCommandRpc as Rpc>::Reply>,
    ),
    #[serde(rename = "sessionActionApproval")]
    SessionActionApproval(
        Envelope<
            <SessionActionApprovalRpc as Rpc>::Target,
            <SessionActionApprovalRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "registerMachineHandoffKey")]
    RegisterMachineHandoffKey(
        Envelope<
            <RegisterMachineHandoffKeyRpc as Rpc>::Target,
            <RegisterMachineHandoffKeyRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "publishMachineHarnessSnapshot")]
    PublishMachineHarnessSnapshot(
        Envelope<
            <PublishMachineHarnessSnapshotRpc as Rpc>::Target,
            <PublishMachineHarnessSnapshotRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "reportMachineOnboardingChallenge")]
    ReportMachineOnboardingChallenge(
        Envelope<
            <ReportMachineOnboardingChallengeRpc as Rpc>::Target,
            <ReportMachineOnboardingChallengeRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "settleMachineOnboardingCeremony")]
    SettleMachineOnboardingCeremony(
        Envelope<
            <SettleMachineOnboardingCeremonyRpc as Rpc>::Target,
            <SettleMachineOnboardingCeremonyRpc as Rpc>::Reply,
        >,
    ),
    #[serde(rename = "reportWorkspaceExtensionProjection")]
    ReportWorkspaceExtensionProjection(
        Envelope<
            <ReportWorkspaceExtensionProjectionRpc as Rpc>::Target,
            <ReportWorkspaceExtensionProjectionRpc as Rpc>::Reply,
        >,
    ),
}

#[expect(
    dead_code,
    reason = "schema projection for production MacCall variants"
)]
#[derive(schemars::JsonSchema)]
#[serde(tag = "call", content = "envelope", deny_unknown_fields)]
pub(super) enum MacProductionCall {
    #[serde(rename = "controlSession")]
    ControlSession(
        Envelope<<ControlSessionRpc as Rpc>::Target, <ControlSessionRpc as Rpc>::Request>,
    ),
    #[serde(rename = "promptSession")]
    PromptSession(Envelope<<PromptSessionRpc as Rpc>::Target, <PromptSessionRpc as Rpc>::Request>),
    #[serde(rename = "stagePromptPart")]
    StagePromptPart(
        Envelope<<StagePromptPartRpc as Rpc>::Target, <StagePromptPartRpc as Rpc>::Request>,
    ),
    #[serde(rename = "readPromptPart")]
    ReadPromptPart(
        Envelope<<ReadPromptPartRpc as Rpc>::Target, <ReadPromptPartRpc as Rpc>::Request>,
    ),
    #[serde(rename = "deliverRemotePromptOutcome")]
    DeliverRemotePromptOutcome(
        Envelope<
            <DeliverRemotePromptOutcomeRpc as Rpc>::Target,
            <DeliverRemotePromptOutcomeRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "deliverEnding")]
    DeliverEnding(Envelope<<DeliverEndingRpc as Rpc>::Target, <DeliverEndingRpc as Rpc>::Request>),
    #[serde(rename = "approvalNotice")]
    ApprovalNotice(
        Envelope<<ApprovalNoticeRpc as Rpc>::Target, <ApprovalNoticeRpc as Rpc>::Request>,
    ),
    #[serde(rename = "startScheduleRun")]
    StartScheduleRun(Envelope<ScheduleRunTarget, StartScheduleRun>),
    #[serde(rename = "createSession")]
    CreateSession(
        Envelope<
            <ExecuteCreateSessionRpc as Rpc>::Target,
            <ExecuteCreateSessionRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "sessionAdmissionApproved")]
    SessionAdmissionApproved(
        Envelope<
            <SessionAdmissionApprovedRpc as Rpc>::Target,
            <SessionAdmissionApprovedRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "applyMachineProfilePolicy")]
    ApplyMachineProfilePolicy(
        Envelope<
            <ApplyMachineProfilePolicyRpc as Rpc>::Target,
            <ApplyMachineProfilePolicyRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "beginMachineOnboarding")]
    BeginMachineOnboarding(
        Envelope<
            <BeginMachineOnboardingRpc as Rpc>::Target,
            <BeginMachineOnboardingRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "submitMachineOnboardingEnvelope")]
    SubmitMachineOnboardingEnvelope(
        Envelope<
            <SubmitMachineOnboardingEnvelopeRpc as Rpc>::Target,
            <SubmitMachineOnboardingEnvelopeRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "cancelMachineOnboarding")]
    CancelMachineOnboarding(
        Envelope<
            <CancelMachineOnboardingRpc as Rpc>::Target,
            <CancelMachineOnboardingRpc as Rpc>::Request,
        >,
    ),
    #[serde(rename = "syncWorkspaceExtensions")]
    SyncWorkspaceExtensions(
        Envelope<
            <SyncWorkspaceExtensionsRpc as Rpc>::Target,
            <SyncWorkspaceExtensionsRpc as Rpc>::Request,
        >,
    ),
}

/// Compile-time exhaustiveness guard: adding a `ToRouter` `DataFrame` variant or
/// field fails compilation here until `MacToRouterFrame` is updated too.
#[expect(
    dead_code,
    reason = "compile-time exhaustiveness guard for MacToRouterFrame"
)]
fn project_data_frame_exhaustive(frame: DataFrame) -> Option<MacToRouterFrame> {
    match frame {
        DataFrame::Welcome {
            machine_id,
            central_time,
            effective_expires_at,
        } => Some(MacToRouterFrame::Welcome {
            machine_id,
            central_time,
            effective_expires_at,
        }),
        DataFrame::Reply {
            correlation_id,
            result,
        } => Some(MacToRouterFrame::Reply {
            correlation_id,
            result,
        }),
        DataFrame::RequestStatusReply {
            correlation_id,
            result,
        } => Some(MacToRouterFrame::RequestStatusReply {
            correlation_id,
            result,
        }),
        DataFrame::Deliver {
            message,
            sender,
            time_left,
            target_generation,
        } => Some(MacToRouterFrame::Deliver {
            message,
            sender,
            time_left,
            target_generation,
        }),
        DataFrame::ReceiptResults {
            correlation_id,
            results,
        } => Some(MacToRouterFrame::ReceiptResults {
            correlation_id,
            results,
        }),
        DataFrame::CentralCallReply {
            correlation_id,
            result,
        } => {
            let projected = match *result {
                TypedCallResult::Refused { reason } => TypedCallResult::Refused { reason },
                TypedCallResult::Answered { reply } => TypedCallResult::Answered {
                    reply: project_central_call_reply_exhaustive(reply)?,
                },
            };
            Some(MacToRouterFrame::CentralCallReply {
                correlation_id,
                result: Box::new(projected),
            })
        }
        DataFrame::CallMac {
            correlation_id,
            request,
        } => Some(MacToRouterFrame::CallMac {
            correlation_id,
            request: Box::new(project_mac_call_exhaustive(*request)?),
        }),
        DataFrame::MachineTokenRenewal {
            correlation_id,
            result,
        } => Some(MacToRouterFrame::MachineTokenRenewal {
            correlation_id,
            result,
        }),
        DataFrame::TicketAuthorityRefused(frame) => {
            Some(MacToRouterFrame::TicketAuthorityRefused(frame))
        }
        DataFrame::RevocationSyncChunk(frame) => Some(MacToRouterFrame::RevocationSyncChunk(frame)),
        DataFrame::RevocationPush(frame) => Some(MacToRouterFrame::RevocationPush(frame)),
        DataFrame::RevocationSyncReady(frame) => Some(MacToRouterFrame::RevocationSyncReady(frame)),
        // ToCentral-only variants are intentionally excluded from Mac ToRouter snapshots.
        DataFrame::MacCapabilities(_)
        | DataFrame::Request { .. }
        | DataFrame::Batch { .. }
        | DataFrame::RequestStatus { .. }
        | DataFrame::Receipts { .. }
        | DataFrame::CallCentral { .. }
        | DataFrame::MacCallReply { .. }
        | DataFrame::RenewMachineToken { .. }
        | DataFrame::SubscribeTicketAuthority(_) => None,
    }
}

fn project_central_call_reply_exhaustive(reply: CentralCallReply) -> Option<MacCentralCallReply> {
    match reply {
        CentralCallReply::RegisterRun(e) => Some(MacCentralCallReply::RegisterRun(e)),
        CentralCallReply::Raise(e) => Some(MacCentralCallReply::Raise(e)),
        CentralCallReply::Stop(e) => Some(MacCentralCallReply::Stop(e)),
        CentralCallReply::ListApprovalsForSession(e) => {
            Some(MacCentralCallReply::ListApprovalsForSession(e))
        }
        CentralCallReply::ReadApprovalForSession(e) => {
            Some(MacCentralCallReply::ReadApprovalForSession(e))
        }
        CentralCallReply::DecideApprovalAsSession(e) => {
            Some(MacCentralCallReply::DecideApprovalAsSession(e))
        }
        CentralCallReply::PassOnApproval(e) => Some(MacCentralCallReply::PassOnApproval(e)),
        CentralCallReply::ReadMachineWorkspaces(e) => {
            Some(MacCentralCallReply::ReadMachineWorkspaces(e))
        }
        CentralCallReply::CheckSessionStartEligibility(e) => {
            Some(MacCentralCallReply::CheckSessionStartEligibility(e))
        }
        CentralCallReply::RegisterFleetSession(e) => {
            Some(MacCentralCallReply::RegisterFleetSession(e))
        }
        CentralCallReply::CloseSession(e) => Some(MacCentralCallReply::CloseSession(e)),
        CentralCallReply::ReopenSession(e) => Some(MacCentralCallReply::ReopenSession(e)),
        CentralCallReply::ListClosedMachineSessions(e) => {
            Some(MacCentralCallReply::ListClosedMachineSessions(e))
        }
        CentralCallReply::EndFleetSession(e) => Some(MacCentralCallReply::EndFleetSession(e)),
        CentralCallReply::EndedSessionsSince(e) => Some(MacCentralCallReply::EndedSessionsSince(e)),
        CentralCallReply::UpdateSessionTitle(e) => Some(MacCentralCallReply::UpdateSessionTitle(e)),
        CentralCallReply::ListWorkspaceSessions(e) => {
            Some(MacCentralCallReply::ListWorkspaceSessions(e))
        }
        CentralCallReply::ControlRemoteSession(e) => {
            Some(MacCentralCallReply::ControlRemoteSession(e))
        }
        CentralCallReply::ReadMachineSessionControlState(e) => {
            Some(MacCentralCallReply::ReadMachineSessionControlState(e))
        }
        CentralCallReply::StageRemotePromptPart(e) => {
            Some(MacCentralCallReply::StageRemotePromptPart(e))
        }
        CentralCallReply::PromptRemoteSession(e) => {
            Some(MacCentralCallReply::PromptRemoteSession(e))
        }
        CentralCallReply::ReadRemotePromptPart(e) => {
            Some(MacCentralCallReply::ReadRemotePromptPart(e))
        }
        CentralCallReply::ReportRemotePromptOutcome(e) => {
            Some(MacCentralCallReply::ReportRemotePromptOutcome(e))
        }
        CentralCallReply::CreateSession(e) => Some(MacCentralCallReply::CreateSession(e)),
        CentralCallReply::ReattachSession(e) => Some(MacCentralCallReply::ReattachSession(e)),
        CentralCallReply::ReportMessageWaits(e) => Some(MacCentralCallReply::ReportMessageWaits(e)),
        CentralCallReply::MessageStatusDetail(e) => {
            Some(MacCentralCallReply::MessageStatusDetail(e))
        }
        CentralCallReply::WakeCommand(e) => Some(MacCentralCallReply::WakeCommand(e)),
        CentralCallReply::ScheduleCommand(e) => Some(MacCentralCallReply::ScheduleCommand(e)),
        CentralCallReply::ReportScheduleRunOutcome(e) => {
            Some(MacCentralCallReply::ReportScheduleRunOutcome(e))
        }
        CentralCallReply::WaitWakeFirstFire(e) => Some(MacCentralCallReply::WaitWakeFirstFire(e)),
        CentralCallReply::KeepWarmCommand(e) => Some(MacCentralCallReply::KeepWarmCommand(e)),
        CentralCallReply::SessionActionApproval(e) => {
            Some(MacCentralCallReply::SessionActionApproval(e))
        }
        CentralCallReply::RegisterMachineHandoffKey(e) => {
            Some(MacCentralCallReply::RegisterMachineHandoffKey(e))
        }
        CentralCallReply::PublishMachineHarnessSnapshot(e) => {
            Some(MacCentralCallReply::PublishMachineHarnessSnapshot(e))
        }
        CentralCallReply::ReportMachineOnboardingChallenge(e) => {
            Some(MacCentralCallReply::ReportMachineOnboardingChallenge(e))
        }
        CentralCallReply::SettleMachineOnboardingCeremony(e) => {
            Some(MacCentralCallReply::SettleMachineOnboardingCeremony(e))
        }
        CentralCallReply::ReportWorkspaceExtensionProjection(e) => {
            Some(MacCentralCallReply::ReportWorkspaceExtensionProjection(e))
        }
        // Person-only replies are never sent to a Mac.
        CentralCallReply::ListOrganizationWorkspaces(_)
        | CentralCallReply::CreateOrganizationWorkspace(_)
        | CentralCallReply::LookupOrganizationWorkspace(_)
        | CentralCallReply::OrganizationTicketSigningKeys(_)
        | CentralCallReply::ReadOrganizationChangeRecords(_)
        | CentralCallReply::RevokeOrganizationMachineEnrollment(_)
        | CentralCallReply::EngineRepair(_)
        | CentralCallReply::ListOrganizationMachines(_)
        | CentralCallReply::SetMachineWorkspaceAllowance(_)
        | CentralCallReply::ListPersonApprovals(_)
        | CentralCallReply::ReadPersonApproval(_)
        | CentralCallReply::DecidePersonApproval(_)
        | CentralCallReply::RecordOwnerDecision(_)
        | CentralCallReply::WorkspaceCollaboration(_)
        | CentralCallReply::WorkspaceBot(_)
        | CentralCallReply::WorkspaceMembership(_)
        | CentralCallReply::WorkspaceJoinRequest(_)
        | CentralCallReply::UpdateOrgWorkspaceSettings(_)
        | CentralCallReply::PersonSessionApproval(_)
        | CentralCallReply::ListPersonSessions(_)
        | CentralCallReply::IssueMachineCapabilityTicket(_)
        | CentralCallReply::ListWorkspaceThreads(_)
        | CentralCallReply::ListThreadPosts(_)
        | CentralCallReply::PostToThread(_)
        | CentralCallReply::FetchPersonInbox(_)
        | CentralCallReply::SendPersonDirectNudge(_)
        | CentralCallReply::AuthorizeSessionReattachment(_)
        | CentralCallReply::McpPerson(_)
        | CentralCallReply::ListMachineHarnessSnapshots(_)
        | CentralCallReply::SetMachineProfilePolicy(_)
        | CentralCallReply::MachineOnboarding(_)
        | CentralCallReply::ReadWorkspaceHarnessUsage(_)
        | CentralCallReply::WorkspaceExtensions(_) => None,
    }
}

fn project_mac_call_exhaustive(call: MacCall) -> Option<MacProductionCall> {
    match call {
        MacCall::DeliverEnding(e) => Some(MacProductionCall::DeliverEnding(e)),
        MacCall::ApprovalNotice(e) => Some(MacProductionCall::ApprovalNotice(e)),
        MacCall::StartScheduleRun(e) => Some(MacProductionCall::StartScheduleRun(e)),
        MacCall::ControlSession(e) => Some(MacProductionCall::ControlSession(e)),
        MacCall::PromptSession(e) => Some(MacProductionCall::PromptSession(e)),
        MacCall::StagePromptPart(e) => Some(MacProductionCall::StagePromptPart(e)),
        MacCall::ReadPromptPart(e) => Some(MacProductionCall::ReadPromptPart(e)),
        MacCall::DeliverRemotePromptOutcome(e) => {
            Some(MacProductionCall::DeliverRemotePromptOutcome(e))
        }
        MacCall::CreateSession(e) => Some(MacProductionCall::CreateSession(e)),
        MacCall::SessionAdmissionApproved(e) => {
            Some(MacProductionCall::SessionAdmissionApproved(e))
        }
        MacCall::ApplyMachineProfilePolicy(e) => {
            Some(MacProductionCall::ApplyMachineProfilePolicy(e))
        }
        MacCall::BeginMachineOnboarding(e) => Some(MacProductionCall::BeginMachineOnboarding(e)),
        MacCall::SubmitMachineOnboardingEnvelope(e) => {
            Some(MacProductionCall::SubmitMachineOnboardingEnvelope(e))
        }
        MacCall::CancelMachineOnboarding(e) => Some(MacProductionCall::CancelMachineOnboarding(e)),
        MacCall::SyncWorkspaceExtensions(e) => Some(MacProductionCall::SyncWorkspaceExtensions(e)),
        #[cfg(any(test, feature = "test-support"))]
        MacCall::MacProbe(_) => None,
    }
}
