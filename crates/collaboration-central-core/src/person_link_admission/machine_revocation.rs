//! A person ends a machine's enrollment on their own person link.

use crate::WorkspaceRuntime;
use central_link_protocol::person_link_rpc::{
    RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentRefusal as Refusal,
    RevokeOrganizationMachineEnrollmentResult as Answer,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_contracts::{
    AdmittedRevoke, MachineEnrollmentRevocationResult, RevocationAuditKey, RevokePermission,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The caller holds the central turn. The floor guards make the commit
    /// fail if the person's or organization's standing changed since admission.
    pub(super) async fn revoke_machine_enrollment_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: RevokeOrganizationMachineEnrollment,
        now: workspace_model::Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<Answer, StoreFailure> {
        if !connection.permits(FleetPermission::RevokeMachine) {
            return Ok(Answer::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        if !connection.has_fresh_second_factor(now.timestamp_millis()) {
            let within_seconds = u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or(StoreFailure::Unavailable)?;
            return Ok(Answer::Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            });
        }
        let organization_id = connection.organization().as_str();
        let statements = vec![
            organization_guard(organization_id, organization)?,
            person_guard(organization_id, connection.person().as_str(), person)?,
        ];
        let authority = AdmittedRevoke {
            actor: connection
                .person()
                .as_str()
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("person_link.person_id"))?,
            audit_key: RevocationAuditKey::PersonLinkOperation(
                String::from(request.operation_id)
                    .try_into()
                    .map_err(|_| corrupt("person_link.revoke.operation_id"))?,
            ),
            permission: RevokePermission::MachineRevoke,
        };
        match self
            .revoke_machine_enrollment(
                authority,
                &request.enrollment_id,
                statements,
                now.timestamp_millis(),
            )
            .await?
        {
            MachineEnrollmentRevocationResult::Revoked {} => Ok(Answer::Revoked {}),
            MachineEnrollmentRevocationResult::NotFound {} => Ok(Answer::NotFound {}),
            MachineEnrollmentRevocationResult::AlreadyEnded {} => Ok(Answer::AlreadyEnded {}),
            // Admission refusals are decided above; the shared revocation never refuses.
            MachineEnrollmentRevocationResult::Refused { .. } => {
                Err(corrupt("person_link.revoke.result"))
            }
        }
    }
}
