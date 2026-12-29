use super::{CentralCall, DispatchedCentralCall, LinkCallRefusal, TypedCentralCallDispatch};

pub(super) fn person_only_refusal(
    request: Option<&CentralCall>,
) -> Option<TypedCentralCallDispatch> {
    if matches!(
        request,
        Some(
            CentralCall::OrganizationTicketSigningKeys(_)
                | CentralCall::ListMachineHarnessSnapshots(_)
                | CentralCall::SetMachineProfilePolicy(_)
                | CentralCall::MachineOnboarding(_)
                | CentralCall::ReadWorkspaceHarnessUsage(_)
                | CentralCall::WorkspaceExtensions(_)
                | CentralCall::WorkspaceCollaboration(_)
                | CentralCall::WorkspaceBot(_)
                | CentralCall::WorkspaceMembership(_)
                | CentralCall::WorkspaceJoinRequest(_)
                | CentralCall::UpdateOrgWorkspaceSettings(_)
                | CentralCall::PersonSessionApproval(_)
                | CentralCall::RecordOwnerDecision(_)
                | CentralCall::AuthorizeSessionReattachment(_)
                | CentralCall::ListWorkspaceThreads(_)
                | CentralCall::ListThreadPosts(_)
                | CentralCall::PostToThread(_)
                | CentralCall::FetchPersonInbox(_)
                | CentralCall::SendPersonDirectNudge(_)
        )
    ) {
        return Some(TypedCentralCallDispatch::Reply(
            DispatchedCentralCall::refused(LinkCallRefusal::NotPermitted),
        ));
    }
    None
}
