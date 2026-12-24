//! Below link admission. The caller supplies an already authenticated socket.
use super::{
    CentralCall, CentralCallReply, CentralStore, GovernanceCaller, HarnessMachineTarget,
    LinkCallRefusal, PersonFrame, StoreResult, TypedCallResult, WorkspaceRuntime, WorkspaceStores,
};
use fleet_signin::authorization_floor_store::{read_organization_floor, read_person_floor};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub async fn fixture_harness_machine(
        &self,
        link: &HarnessMachineTarget,
        request: CentralCall,
    ) -> StoreResult<TypedCallResult<CentralCallReply>> {
        let _turn = self.execution.take_central_turn().await;
        super::HarnessAccounts::new(self)
            .harness_machine_held(&link.machine_id, &link.enrollment_id, request)
            .await
    }
    pub async fn fixture_harness_person(
        &self,
        connection: &crate::PersonSocketAttachment,
        wire: &str,
    ) -> StoreResult<TypedCallResult<CentralCallReply>> {
        let turn = self.execution.take_central_turn().await;
        let host = self.execution.statement_host();
        let org = self.execution.organization();
        let now = self.execution.now()?.timestamp_millis();
        let refused = TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted,
        };
        if org != connection.organization() || !connection.is_current(now) {
            return Ok(refused);
        }
        let Some(organization) = read_organization_floor(host, org.as_str()).await? else {
            return Ok(refused);
        };
        let Some(person) =
            read_person_floor(host, org.as_str(), connection.person().as_str()).await?
        else {
            return Ok(refused);
        };
        if !connection.still_matches(&organization, &person) {
            return Ok(refused);
        }
        let caller = GovernanceCaller::from_person_link(connection, now, organization, person);
        let frame = central_person_link::dispatch(connection, wire);
        if matches!(frame, PersonFrame::ProtocolViolation { .. }) {
            return Ok(refused);
        }
        super::HarnessAccounts::new(self)
            .handle_harness_person(&caller, frame, turn)
            .await
            .map(|(_, reply)| reply)
    }
}
