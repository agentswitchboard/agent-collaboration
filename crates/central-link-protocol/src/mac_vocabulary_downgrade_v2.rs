//! Vocabulary `< 2` downgrade rules (`v0.1.256` and `v0.1.257` Macs): adapts
//! `ReadApprovalForSessionReply::Request` views via `RequestView::older_mac_form`,
//! failing closed with `LinkCallRefusal::CentralFault` if projection fails.

#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use approval_request_protocol::ReadApprovalForSessionReply;
use fleet_rpc::Envelope;

use crate::{CentralCallReply, DataFrame, LinkCallRefusal, TypedCallResult};

pub(super) fn adapt_data_frame_below_2(frame: &DataFrame) -> Option<DataFrame> {
    match frame {
        DataFrame::CentralCallReply {
            correlation_id,
            result,
        } => downgrade_central_call_result_below_2(result).map(|result| {
            DataFrame::CentralCallReply {
                correlation_id: correlation_id.clone(),
                result: Box::new(result),
            }
        }),
        DataFrame::Welcome { .. }
        | DataFrame::Reply { .. }
        | DataFrame::RequestStatusReply { .. }
        | DataFrame::Deliver { .. }
        | DataFrame::ReceiptResults { .. }
        | DataFrame::CallMac { .. }
        | DataFrame::MachineTokenRenewal { .. }
        | DataFrame::TicketAuthorityRefused(_)
        | DataFrame::RevocationSyncChunk(_)
        | DataFrame::RevocationPush(_)
        | DataFrame::RevocationSyncReady(_)
        | DataFrame::MacCapabilities(_)
        | DataFrame::Request { .. }
        | DataFrame::Batch { .. }
        | DataFrame::RequestStatus { .. }
        | DataFrame::Receipts { .. }
        | DataFrame::CallCentral { .. }
        | DataFrame::MacCallReply { .. }
        | DataFrame::RenewMachineToken { .. }
        | DataFrame::SubscribeChanges { .. }
        | DataFrame::ChangesSubscribed { .. }
        | DataFrame::CentralChanged { .. }
        | DataFrame::SubscribeTicketAuthority(_) => None,
    }
}

fn downgrade_central_call_result_below_2(
    result: &TypedCallResult<CentralCallReply>,
) -> Option<TypedCallResult<CentralCallReply>> {
    match result {
        TypedCallResult::Refused { .. } => None,
        TypedCallResult::Answered { reply } => match reply {
            CentralCallReply::ReadApprovalForSession(envelope) => match &envelope.body {
                ReadApprovalForSessionReply::Request { view } => match view.older_mac_form() {
                    Ok(None) => None,
                    Ok(Some(older)) => Some(TypedCallResult::Answered {
                        reply: CentralCallReply::ReadApprovalForSession(Envelope {
                            target: envelope.target.clone(),
                            body: ReadApprovalForSessionReply::Request {
                                view: Box::new(older),
                            },
                        }),
                    }),
                    Err(_) => Some(TypedCallResult::Refused {
                        reason: LinkCallRefusal::CentralFault,
                    }),
                },
                ReadApprovalForSessionReply::NotVisible {} => None,
            },
            CentralCallReply::RegisterRun(_)
            | CentralCallReply::Raise(_)
            | CentralCallReply::Stop(_)
            | CentralCallReply::ListApprovalsForSession(_)
            | CentralCallReply::DecideApprovalAsSession(_)
            | CentralCallReply::PassOnApproval(_)
            | CentralCallReply::ReadMachineWorkspaces(_)
            | CentralCallReply::CheckSessionStartEligibility(_)
            | CentralCallReply::RegisterFleetSession(_)
            | CentralCallReply::CloseSession(_)
            | CentralCallReply::ReopenSession(_)
            | CentralCallReply::ListClosedMachineSessions(_)
            | CentralCallReply::EndFleetSession(_)
            | CentralCallReply::EndedSessionsSince(_)
            | CentralCallReply::PromoteEphemeralSession(_)
            | CentralCallReply::UpdateSessionTitle(_)
            | CentralCallReply::ListWorkspaceSessions(_)
            | CentralCallReply::ControlRemoteSession(_)
            | CentralCallReply::ReadMachineSessionControlState(_)
            | CentralCallReply::StageRemotePromptPart(_)
            | CentralCallReply::PromptRemoteSession(_)
            | CentralCallReply::ReadRemotePromptPart(_)
            | CentralCallReply::ReportRemotePromptOutcome(_)
            | CentralCallReply::CreateSession(_)
            | CentralCallReply::ReattachSession(_)
            | CentralCallReply::ReportMessageWaits(_)
            | CentralCallReply::MessageStatusDetail(_)
            | CentralCallReply::WakeCommand(_)
            | CentralCallReply::ScheduleCommand(_)
            | CentralCallReply::ReportScheduleRunOutcome(_)
            | CentralCallReply::WaitWakeFirstFire(_)
            | CentralCallReply::KeepWarmCommand(_)
            | CentralCallReply::SessionActionApproval(_)
            | CentralCallReply::ListOrganizationWorkspaces(_)
            | CentralCallReply::CreateOrganizationWorkspace(_)
            | CentralCallReply::LookupOrganizationWorkspace(_)
            | CentralCallReply::OrganizationTicketSigningKeys(_)
            | CentralCallReply::ReadOrganizationChangeRecords(_)
            | CentralCallReply::RevokeOrganizationMachineEnrollment(_)
            | CentralCallReply::EngineRepair(_)
            | CentralCallReply::ListOrganizationMachines(_)
            | CentralCallReply::SetMachineWorkspaceAllowance(_)
            | CentralCallReply::ActivateApprovalLeaseAck(_)
            | CentralCallReply::ExpireApprovalLease(_)
            | CentralCallReply::GrantApprovalLease(_)
            | CentralCallReply::RevokeApprovalLease(_)
            | CentralCallReply::ListApprovalLeases(_)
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
            | CentralCallReply::PersonListSchedules(_)
            | CentralCallReply::PersonDisableSchedule(_)
            | CentralCallReply::PersonManageSchedule(_)
            | CentralCallReply::PersonEnableSchedule(_)
            | CentralCallReply::PersonListRetiredWakes(_)
            | CentralCallReply::PersonRetryWakeDelivery(_)
            | CentralCallReply::PersonDiscardWakeDelivery(_)
            | CentralCallReply::PersonDeleteWorkLogText(_)
            | CentralCallReply::PersonCloseSession(_)
            | CentralCallReply::PersonReopenSession(_)
            | CentralCallReply::ListPersonSessions(_)
            | CentralCallReply::IssueMachineCapabilityTicket(_)
            | CentralCallReply::ListWorkspaceThreads(_)
            | CentralCallReply::ListThreadPosts(_)
            | CentralCallReply::PostToThread(_)
            | CentralCallReply::FetchPersonInbox(_)
            | CentralCallReply::SendPersonDirectNudge(_)
            | CentralCallReply::AuthorizeSessionReattachment(_)
            | CentralCallReply::McpPerson(_) => None,
        },
    }
}
