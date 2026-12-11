//! V2.5 on real SQLite: two Gmail accounts behind one connector in one
//! workspace, `work_gmail` (org-shared) and `personal_gmail` (Alice's own,
//! D12). `list_tools` names each `<alias>__<tool>` once, on its own
//! attachment, and `evaluate_and_start` routes each name to its own account
//! with no collision, even for identical arguments.
use super::test_fixtures::{ALICE, MANAGER, QUINN, W, World, at, person, tool, workspace};
use super::{AttachRequest, ConnectorRegistration};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AttachmentBindingRequest, ConnectorDefaults, ConnectorScope, McpPersonReply,
    McpPortalReply, ToolRuleSetting,
};
use serde_json::json;
use workspace_model::mcp_control_plane::{
    AttachmentLoadingMode, AttachmentSubjectPolicy, ConnectorAuthMode, McpAccountId,
    McpAttachmentId, McpBackendKind, McpConnectorId, McpToolDescriptors, ToolRuleMode,
};

fn allow() -> ToolRuleSetting {
    ToolRuleSetting::Explicit {
        mode: ToolRuleMode::Allow,
    }
}

async fn gmail_connector(world: &World) -> McpConnectorId {
    let reply = world
        .plane()
        .register_connector(
            &person(QUINN),
            MANAGER,
            ConnectorRegistration {
                scope: ConnectorScope::Org {},
                display_name: "Gmail".into(),
                endpoint_url: "https://mcp.gmail.example/mcp".try_into().unwrap(),
                backend_kind: McpBackendKind::RemoteMcp,
                auth_mode: ConnectorAuthMode::Oauth2McpDcr,
                defaults: ConnectorDefaults {
                    default_mode: ToolRuleMode::Ask,
                    per_tool: Default::default(),
                },
                org_hard_ceiling: None,
                tools: McpToolDescriptors::try_from(vec![
                    tool("list_messages", 1),
                    tool("send_email", 1),
                ])
                .unwrap(),
            },
            at(0),
        )
        .await
        .unwrap();
    let McpPersonReply::Connector { connector } = reply else {
        panic!("{reply:?}")
    };
    connector.connector_id
}

/// Quinn enables `personal_gmail` for Alice; she binds her own account and
/// reviews her own rule (D12).
async fn alices_personal_gmail(
    world: &World,
    connector: &McpConnectorId,
    account: &McpAccountId,
) -> McpAttachmentId {
    let enabled = world
        .plane()
        .attach_connector(
            &person(QUINN),
            AttachRequest {
                workspace: workspace(W),
                connector: connector.clone(),
                binding: AttachmentBindingRequest::PersonalOwnerOnly {
                    owner_person_id: person(ALICE),
                },
                alias: "personal_gmail".try_into().unwrap(),
                ceiling: ToolRuleMode::Allow,
                subject_policy: AttachmentSubjectPolicy::AllMembersAndMachines,
                loading_mode: AttachmentLoadingMode::Direct,
            },
            at(0),
        )
        .await
        .unwrap();
    let McpPersonReply::Attachment { attachment } = enabled else {
        panic!("{enabled:?}")
    };
    let bound = world
        .plane()
        .bind_personal_account(&person(ALICE), &attachment.attachment_id, account, at(1))
        .await
        .unwrap();
    assert!(
        matches!(bound, McpPersonReply::Attachment { .. }),
        "{bound:?}"
    );
    world
        .review(
            &attachment.attachment_id,
            ALICE,
            &[("list_messages", allow())],
        )
        .await;
    attachment.attachment_id
}

#[tokio::test]
async fn two_gmail_accounts_route_each_alias_to_its_own_account() {
    let world = World::new().await;
    let connector = gmail_connector(&world).await;
    let work_account = world
        .connect_as(
            &connector,
            AccountOwnership::OrgShared {},
            QUINN,
            "work@example.com",
        )
        .await;
    let personal_account = world
        .connect_as(
            &connector,
            AccountOwnership::PersonalOwnerOnly {
                owner_person_id: person(ALICE),
            },
            ALICE,
            "alice@example.com",
        )
        .await;
    let work = world
        .attach_org(
            &connector,
            &work_account,
            "work_gmail",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    world
        .review(&work, QUINN, &[("list_messages", allow())])
        .await;
    let personal = alices_personal_gmail(&world, &connector, &personal_account).await;
    let alice = world.person_caller(ALICE, W);
    let McpPortalReply::Tools { tools } = world.plane().list_tools(&alice).await.unwrap() else {
        panic!()
    };
    let mut exposed: Vec<(String, McpAttachmentId)> = tools
        .into_iter()
        .map(|tool| (tool.exposed_name, tool.attachment_id))
        .collect();
    exposed.sort();
    assert_eq!(
        exposed,
        [
            ("personal_gmail__list_messages".to_owned(), personal.clone()),
            ("work_gmail__list_messages".to_owned(), work.clone()),
        ],
        "unreviewed send_email is hidden; each alias names its own attachment"
    );
    let mut operations = Vec::new();
    for (exposed_name, attachment, account) in [
        ("work_gmail__list_messages", &work, &work_account),
        (
            "personal_gmail__list_messages",
            &personal,
            &personal_account,
        ),
    ] {
        let started = world
            .plane()
            .evaluate_and_start(&alice, exposed_name, json!({"q": "inbox"}), None, at(10))
            .await
            .unwrap();
        let McpPortalReply::Armed { dispatch } = started.reply else {
            panic!("{exposed_name}: {:?}", started.reply)
        };
        assert_eq!(&dispatch.attachment_id, attachment, "{exposed_name}");
        assert_eq!(
            dispatch.account_id.as_ref(),
            Some(account),
            "{exposed_name}"
        );
        operations.push(dispatch.operation_id);
    }
    assert_ne!(
        operations[0], operations[1],
        "identical arguments on two accounts are two calls"
    );
    assert_ne!(work_account, personal_account);
}
