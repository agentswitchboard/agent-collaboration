use super::*;
pub(super) fn admission_input(id: &str) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: id.to_owned(),
        workspace_id: SESSION_WORKSPACE.to_owned(),
        harness: Some("codex".to_owned()),
        approval_id: None,
    }
}

pub(super) fn create_input(
    creator: &SessionRef,
    working_directory: &Path,
    operation: &str,
) -> ConversationCreateInput {
    ConversationCreateInput {
        session_kind: None,
        operation_id: operation.to_owned().try_into().expect("create operation"),
        endpoint: creator.endpoint.clone(),
        working_directory: working_directory.to_owned(),
        access: RouterAccess::WorkspaceWrite,
        created_by: creator.clone().into(),
        approver: None,
        generation: None,
        model: Some("gpt-5.6-sol".to_owned()),
        mode: None,
        effort: Some("medium".to_owned()),
        fast: None,
        fork: None,
        root_message_id: None,
        work_roots: Vec::new(),
        full_access_approval_id: None,
    }
}

pub(super) async fn load(
    access: &CollaborationAccess,
    target: SessionRef,
    caller: &SessionRef,
    workspace: &Path,
) {
    let resumed = ConversationClient::connect(access, &target.endpoint)
        .await
        .expect("advertised Codex ACP channel")
        .load(
            ConversationLoadInput {
                operation_id: None,
                target: target.clone(),
                working_directory: workspace.to_owned(),
                requested_by: caller.clone().into(),
                approver: None,
                access: RouterAccess::WorkspaceWrite,
                generation: None,
            },
            CALL_BUDGET,
        )
        .await
        .expect("Codex ACP load");
    assert!(
        matches!(resumed, ConversationOperationResult::Completed { target: loaded, .. } if loaded == target)
    );
}

/// Central allows only ordinary sessions to create delegates. Register an ordinary
/// managed parent through the same eligibility and registration RPCs as an operator.
pub(super) async fn register_managed_parent(
    runtime: &CollaborationRuntime,
    endpoint: &EndpointRef,
    workspace: &Path,
) -> SessionRef {
    use collaboration_protocol::{
        ConversationCreateRequest, ProviderIdentity, ProviderRequestedPolicy,
    };
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    use switchboard_session_store_contracts::ProviderSessionRecord;

    let target = SessionRef {
        endpoint: endpoint.clone(),
        session_id: MANAGED_LEAD
            .to_owned()
            .try_into()
            .expect("ordinary managed id"),
    };
    let registrar = runtime.registration_for_test().expect("Host registrar");
    let owner = ProviderIdentity::Human {
        human_id: "fixture-owner".to_owned().try_into().expect("owner"),
    };
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: "019f0000-0000-7000-8000-000000006c04"
            .to_owned()
            .try_into()
            .expect("operator create id"),
        endpoint: endpoint.clone(),
        generation: None,
        working_directory: workspace
            .display()
            .to_string()
            .try_into()
            .expect("workspace directory"),
        created_by: owner.clone(),
        approver: owner,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: (String::from(endpoint.endpoint_id.clone()) != "codex-local").then(|| {
            collaboration_protocol::ProviderRequestedSettings {
                mode: Some("auto".to_owned()),
                ..Default::default()
            }
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = registrar
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(
                    SESSION_WORKSPACE.parse().expect("workspace"),
                ),
            },
        )
        .expect("operator admission");
    let (request, prepared) = registrar
        .prepare_start(admitted)
        .await
        .expect("ordinary start eligibility");
    prepared
        .with_record(move |target, updated_at_ms| ProviderSessionRecord {
            desired_state: Default::default(),
            target,
            working_directory: request.working_directory,
            requested_policy: request.requested_policy,
            created_by: request.created_by,
            approver: request.approver,
            updated_at_ms,
            resume: Default::default(),
            antigravity_account_id: None,
        })
        .register_opening(target.clone(), &CancellationToken::new())
        .await
        .expect("ordinary parent registered");
    target
}

pub(super) async fn admit_lead(
    stack: &ManagedCodexStack,
    runtime: &CollaborationRuntime,
) -> (SessionRef, Vec<Vec<SqlValue>>) {
    let endpoint = EndpointRef {
        service_id: runtime.service_id().clone(),
        endpoint_id: "codex-local".to_owned().try_into().expect("Codex endpoint"),
    };
    let admission = runtime
        .interactive_session_admission()
        .expect("interactive admission");
    let InteractiveAdmissionOutcome::PendingApproval(approval) = admission
        .admit(admission_input(INTERACTIVE_LEAD))
        .await
        .expect("interactive approval raised")
    else {
        panic!("a directly opened chat did not ask for owner approval");
    };
    stack
        .central
        .approve_session_as_owner(approval.approval_id.as_str())
        .await
        .expect("owner approves the interactive Lead");
    let InteractiveAdmissionOutcome::Admitted(lead) = admission
        .admit(InteractiveAdmissionInput {
            approval_id: Some(approval.approval_id.as_str().to_owned()),
            ..admission_input(INTERACTIVE_LEAD)
        })
        .await
        .expect("interactive Lead admitted")
    else {
        panic!("approved Lead was not admitted");
    };
    assert_eq!(lead.session.endpoint, endpoint);
    let expected_approvals = vec![vec![SqlValue::Text(
        approval.approval_id.as_str().to_owned(),
    )]];

    assert_eq!(stack.approval_ids().await, expected_approvals);
    (lead.session, expected_approvals)
}
