use super::{
    CentralLinkRpc, CentralStore, DispatchedCentralCall, Envelope, LinkCallRefusal, StoreFailure,
    TypedCallResult, TypedCentralCallDispatch, WorkspaceRuntime, WorkspaceStores,
};
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// One machine session approval call (`initiative/D119`, P1).
    pub(super) async fn dispatch_session_action_approval(
        &self,
        machine: &crate::ValidatedMachineConnection,
        request: Envelope<
            fleet_identity_protocol::OrganizationId,
            central_link_protocol::session_action_approval_rpc::SessionActionApprovalOp,
        >,
    ) -> Result<TypedCentralCallDispatch, StoreFailure> {
        use central_link_protocol::session_action_approval_rpc::SessionActionApprovalRpc;
        if &request.target != machine.organization_id() {
            return Ok(TypedCentralCallDispatch::Reply(
                DispatchedCentralCall::refused(LinkCallRefusal::WrongTarget),
            ));
        }
        let turn = self.execution.take_central_turn_for_admission().await;
        let now = self.execution.now()?;
        let body = self
            .execute_session_action_approval_held(machine, request.body, now)
            .await;
        drop(turn);
        let result = match body {
            Ok(body) => TypedCallResult::Answered {
                reply: SessionActionApprovalRpc::reply(Envelope {
                    target: request.target,
                    body,
                }),
            },
            Err(StoreFailure::AnswerLost) => return Err(StoreFailure::AnswerLost),
            Err(_) => TypedCallResult::Refused {
                reason: LinkCallRefusal::CentralFault,
            },
        };
        Ok(TypedCentralCallDispatch::Reply(DispatchedCentralCall {
            result: Box::new(result),
            registered_run: None,
            completion: None,
        }))
    }
}
