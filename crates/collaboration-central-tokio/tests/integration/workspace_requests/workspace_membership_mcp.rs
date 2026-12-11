//! D12 through the real `WorkspaceMembership` write on the Tokio host's store
//! (`switchboard-mcp-portal` DEL-MP-1a): when Alice leaves W, or a Manager
//! removes her, her personal MCP integration pauses in that same membership
//! batch. A batch refused at commit (a Sign-in floor moved under the caller)
//! rolls back the removal and the pause together.
use super::support::{Fixture, organization, text};
use super::workspace_governance_support::{
    ALICE, OWNER, OrgRole, Runtime, caller, create, governance, membership, person, rows,
    set_person_floor,
};
use super::workspace_membership::{add, leave, remove};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AttachmentBindingRequest, ConnectorDefaults, ConnectorScope, McpPersonReply,
    McpPortalReply,
};
use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipReply as Reply, WorkspaceMembershipRequest as Request,
};
use central_storage::StoreFailure;
use collaboration_central_core::mcp_control_plane::{
    AttachRequest, CatalogAuthority, ConnectorRegistration, McpControlPlane,
};
use fleet_runtime_ports::IdSource;
use std::sync::atomic::{AtomicU64, Ordering};
use workspace_ids::WorkspaceId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AttachmentLoadingMode, AttachmentSubjectPolicy, ConnectorAuthMode, McpAttachmentId,
    McpBackendKind, McpToolDescriptor, McpToolDescriptors, McpToolName, ToolRuleMode,
};
use workspace_model::workspace_membership::WorkspaceRole;

/// UUIDv7 ids from a counter, apart from the runtime's own.
#[derive(Default)]
struct PlaneIds(AtomicU64);

impl IdSource for PlaneIds {
    fn new_id(&self) -> uuid::Uuid {
        let next = self.0.fetch_add(1, Ordering::SeqCst);
        format!("01b00000-0000-7000-8000-{next:012x}")
            .parse()
            .unwrap()
    }
}

fn now() -> Timestamp {
    "2026-12-10T10:00:00.000Z".parse().unwrap()
}

/// Alice's personal Gmail-like integration in `workspace`: enabled by the
/// Owner (its Manager), bound by Alice to her own connected account.
async fn alice_personal_integration(runtime: &Runtime, workspace: &WorkspaceId) -> McpAttachmentId {
    let organization = organization();
    let ids = PlaneIds::default();
    let plane = McpControlPlane::new(runtime.runtime().statement_host(), &ids, &organization);
    let registered = plane
        .register_connector(
            &person(OWNER),
            CatalogAuthority {
                manages_organization: true,
            },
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
                tools: McpToolDescriptors::try_from(vec![McpToolDescriptor {
                    tool_name: McpToolName::try_from("send_email").unwrap(),
                    schema_revision: 1,
                    input_schema: serde_json::json!({"type": "object"}),
                    required_scopes: Vec::new(),
                }])
                .unwrap(),
            },
            now(),
        )
        .await
        .unwrap();
    let McpPersonReply::Connector { connector } = registered else {
        panic!("{registered:?}")
    };
    let enabled = plane
        .attach_connector(
            &person(OWNER),
            AttachRequest {
                workspace: workspace.clone(),
                connector: connector.connector_id.clone(),
                binding: AttachmentBindingRequest::PersonalOwnerOnly {
                    owner_person_id: person(ALICE),
                },
                alias: "personal_gmail".try_into().unwrap(),
                ceiling: ToolRuleMode::Allow,
                subject_policy: AttachmentSubjectPolicy::AllMembersAndMachines,
                loading_mode: AttachmentLoadingMode::Direct,
            },
            now(),
        )
        .await
        .unwrap();
    let McpPersonReply::Attachment { attachment } = enabled else {
        panic!("{enabled:?}")
    };
    let prepared = plane
        .start_account_connect(
            &person(ALICE),
            CatalogAuthority {
                manages_organization: false,
            },
            &connector.connector_id,
            AccountOwnership::PersonalOwnerOnly {
                owner_person_id: person(ALICE),
            },
            None,
            now(),
        )
        .await
        .unwrap();
    let McpPersonReply::CeremonyPrepared { ceremony } = prepared else {
        panic!("{prepared:?}")
    };
    let activated = plane
        .activate_account(
            &ceremony.account_id,
            &ceremony.ceremony_id,
            0,
            1,
            "alice@example.com",
            &[],
            &[],
            now(),
        )
        .await
        .unwrap();
    assert!(
        matches!(activated, McpPortalReply::AccountActivated { .. }),
        "{activated:?}"
    );
    let bound = plane
        .bind_personal_account(
            &person(ALICE),
            &attachment.attachment_id,
            &ceremony.account_id,
            now(),
        )
        .await
        .unwrap();
    assert!(
        matches!(bound, McpPersonReply::Attachment { .. }),
        "{bound:?}"
    );
    attachment.attachment_id
}

async fn attachment_state(
    runtime: &Runtime,
    attachment: &McpAttachmentId,
) -> Vec<Vec<central_storage::SqlValue>> {
    rows(
        runtime,
        "SELECT state FROM workspace_mcp_attachments WHERE attachment_id=?",
        vec![text(attachment)],
    )
    .await
}

async fn autopauses(
    runtime: &Runtime,
    attachment: &McpAttachmentId,
) -> Vec<Vec<central_storage::SqlValue>> {
    rows(
        runtime,
        "SELECT actor_kind FROM permission_change_events WHERE attachment_id=? AND event_kind='owner_left_autopaused'",
        vec![text(attachment)],
    )
    .await
}

async fn alice_membership(
    runtime: &Runtime,
    workspace: &WorkspaceId,
) -> Vec<Vec<central_storage::SqlValue>> {
    rows(
        runtime,
        "SELECT state FROM workspace_members WHERE workspace_id=? AND person_id=?",
        vec![text(workspace), text(person(ALICE))],
    )
    .await
}

/// Who ends Alice's membership: Alice leaving, or the Owner removing her.
#[derive(Clone, Copy, Debug)]
enum Ending {
    AliceLeaves,
    OwnerRemoves,
}

#[tokio::test]
async fn ending_the_owner_membership_pauses_her_personal_integration_in_the_same_batch() {
    for ending in [Ending::AliceLeaves, Ending::OwnerRemoves] {
        let fixture = Fixture::new().await;
        let runtime = governance(&fixture).await;
        let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
        let workspace = create(&runtime, &owner, 0x7001, "Mail").await;
        assert!(matches!(
            membership(
                &runtime,
                &owner,
                add(0x7002, &workspace, ALICE, WorkspaceRole::WorkspaceOperator)
            )
            .await,
            Reply::Member { .. }
        ));
        let attachment = alice_personal_integration(&runtime, &workspace).await;
        assert_eq!(
            attachment_state(&runtime, &attachment).await,
            [[text("enabled")]]
        );
        let (actor, role, request): (u32, OrgRole, Request) = match ending {
            Ending::AliceLeaves => (ALICE, OrgRole::Member, leave(0x7003, &workspace)),
            Ending::OwnerRemoves => (OWNER, OrgRole::Owner, remove(0x7003, &workspace, ALICE)),
        };
        // The caller's Sign-in floor moves after it was read: the membership
        // batch's floor guard fails at commit, and nothing of it lands.
        let stale = caller(&runtime, actor, role, true).await;
        set_person_floor(&runtime, actor, 2, "active").await;
        assert_eq!(
            runtime
                .execute_workspace_membership(&stale, request.clone())
                .await,
            Err(StoreFailure::Unavailable),
            "{ending:?}"
        );
        assert_eq!(
            alice_membership(&runtime, &workspace).await,
            [[text("active")]],
            "{ending:?}"
        );
        assert_eq!(
            attachment_state(&runtime, &attachment).await,
            [[text("enabled")]],
            "{ending:?}"
        );
        assert!(
            autopauses(&runtime, &attachment).await.is_empty(),
            "{ending:?}"
        );
        // Against the current floor the same operation commits: the
        // membership ends and the integration pauses, once.
        let current = caller(&runtime, actor, role, true).await;
        let ended = membership(&runtime, &current, request.clone()).await;
        assert!(
            matches!(ended, Reply::Left { .. } | Reply::Removed { .. }),
            "{ending:?} {ended:?}"
        );
        assert_ne!(
            alice_membership(&runtime, &workspace).await,
            [[text("active")]],
            "{ending:?}"
        );
        assert_eq!(
            attachment_state(&runtime, &attachment).await,
            [[text("paused")]],
            "{ending:?}"
        );
        assert_eq!(
            autopauses(&runtime, &attachment).await,
            [[text("system")]],
            "{ending:?}"
        );
        // A retry replays the answer and pauses nothing again.
        assert_eq!(
            membership(&runtime, &current, request).await,
            ended,
            "{ending:?}"
        );
        assert_eq!(
            autopauses(&runtime, &attachment).await.len(),
            1,
            "{ending:?}"
        );
        fixture.host.close().await;
    }
}
