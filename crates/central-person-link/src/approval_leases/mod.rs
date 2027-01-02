use central_link_protocol::{
    CorrelationId, LinkCallRefusal,
    person_link_rpc::{GrantApprovalLeaseRpc, ListApprovalLeasesRpc, RevokeApprovalLeaseRpc},
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{Envelope, Rpc};
use fleet_signin::approval_person_commands::{
    ApprovalLeaseCommand, ApprovalLeaseOperation, ApprovalPersonOperation,
};

use crate::{PersonClientType, PersonFrame, PersonSocketAttachment, gateway_policy::refusal};

pub(crate) fn approval(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    operation: ApprovalPersonOperation,
) -> PersonFrame {
    // The client-type policy for approvals, consulted on every approval frame.
    if !connection.client_type().allows_approval() {
        return refusal(correlation, LinkCallRefusal::NotPermitted);
    }
    if operation.organization() != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    PersonFrame::Approval {
        correlation,
        operation,
    }
}

fn approval_lease(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    organization: OrganizationId,
    operation: ApprovalLeaseOperation,
) -> PersonFrame {
    if connection.client_type() != PersonClientType::Web {
        return refusal(correlation, LinkCallRefusal::NotPermitted);
    }
    approval(
        connection,
        correlation,
        ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
            organization,
            operation,
        }),
    )
}

pub(crate) fn grant(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, <GrantApprovalLeaseRpc as Rpc>::Request>,
) -> PersonFrame {
    approval_lease(
        connection,
        correlation,
        request.target,
        ApprovalLeaseOperation::Grant(request.body),
    )
}

pub(crate) fn revoke(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, <RevokeApprovalLeaseRpc as Rpc>::Request>,
) -> PersonFrame {
    approval_lease(
        connection,
        correlation,
        request.target,
        ApprovalLeaseOperation::Revoke(request.body),
    )
}

pub(crate) fn list(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, <ListApprovalLeasesRpc as Rpc>::Request>,
) -> PersonFrame {
    approval_lease(
        connection,
        correlation,
        request.target,
        ApprovalLeaseOperation::List(request.body),
    )
}
