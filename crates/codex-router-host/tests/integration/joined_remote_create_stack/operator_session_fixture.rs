use super::*;
impl MacNode {
    pub(in super::super) async fn start_operator_session(
        &self,
        operation_id: &str,
        workspace_id: WorkspaceId,
        work_dir: &Path,
    ) -> (SessionRef, CentralSessionId, String) {
        self.start_operator_session_on(self.endpoint.clone(), operation_id, workspace_id, work_dir)
            .await
    }

    pub(in super::super) async fn start_operator_session_on(
        &self,
        endpoint: EndpointRef,
        operation_id: &str,
        workspace_id: WorkspaceId,
        work_dir: &Path,
    ) -> (SessionRef, CentralSessionId, String) {
        let op_id = OperationId::try_from(operation_id.to_owned()).unwrap();
        let caller = ProviderIdentity::Session(SessionRef {
            endpoint: endpoint.clone(),
            session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
        });
        let request = ConversationCreateRequest {
            session_kind: None,
            operation_id: op_id.clone(),
            endpoint,
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                work_dir.to_string_lossy().into_owned(),
            )
            .unwrap(),
            created_by: caller.clone(),
            approver: caller,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("acceptEdits".to_owned()),
                model: None,
                effort: None,
                fast: None,
            }),
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let admitted = self
            .supervisor
            .admit_fixture_start_for_test(
                request,
                ProviderStartAuthority::Operator {
                    workspace: OperatorWorkspaceSelection::Named(workspace_id),
                },
            )
            .unwrap_or_else(|e| panic!("admit operator session: {}", e.message()));
        self.supervisor
            .create_admitted_for_test(admitted)
            .await
            .unwrap();
        let waited = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: op_id,
                timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        else {
            panic!("expected Created settlement");
        };
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap();
        let Some(ProviderRegistrationState::Registered { binding, .. }) = state else {
            panic!("expected registered provider session");
        };
        let session_str = String::from(target.session_id.clone());
        let token = captured_token_for(&self.capture_path, &session_str);
        (target, binding.central_session_id, token)
    }
}
