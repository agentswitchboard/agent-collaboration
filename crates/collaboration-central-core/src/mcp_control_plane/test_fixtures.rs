//! One organization on real SQLite: workspace W (and W2), Manager Quinn,
//! operator Alice, Bob in W2 only, an enrolled Lab Mac with a live session in
//! W, and a Workspace Bot in W; plus a counter id source and a fixed clock.
use super::test_store::SqliteCentral;
use super::{
    CatalogAuthority, ConnectorRegistration, McpCallerIdentity, McpControlPlane, VerifiedMcpCaller,
};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AttachmentBindingRequest, ConnectorDefaults, ConnectorScope, McpPersonReply,
    McpPortalReply, RequestedToolRule, ToolRuleSetting,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::IdSource;
use std::sync::atomic::{AtomicU64, Ordering};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AttachmentLoadingMode, AttachmentSubjectPolicy, ConnectorAuthMode, McpAccountId,
    McpAttachmentId, McpBackendKind, McpConnectorId, McpToolDescriptor, McpToolDescriptors,
    McpToolName, ToolRuleMode,
};

pub(super) const ORG: &str = "019f0000-0000-7000-8000-000000000001";
pub(super) const W: &str = "019f0000-0000-7000-8000-00000000000a";
pub(super) const W2: &str = "019f0000-0000-7000-8000-00000000000b";
pub(super) const QUINN: &str = "019f0000-0000-7000-8000-00000000b0b0";
pub(super) const ALICE: &str = "019f0000-0000-7000-8000-0000000a11ce";
pub(super) const BOB: &str = "019f0000-0000-7000-8000-0000000000b0";
pub(super) const MACHINE: &str = "019f0000-0000-7000-8000-00000000aac0";
pub(super) const SESSION: &str = "019f0000-0000-7000-8000-00000000505e";
pub(super) const BOT: &str = "019f0000-0000-7000-8000-00000000b077";
pub(super) const START: &str = "2026-12-10T10:00:00.000Z";

const SEED: &str = "
INSERT INTO directory_workspaces(workspace_id,name,description,state,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-00000000000a','W','','active','2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z'),
 ('019f0000-0000-7000-8000-00000000000b','W2','','active','2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
INSERT INTO signin_authorization_floors(id,minimum_revision,state,permission_policy_digest,request_reject_through_ms,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000001',3,'active','cae0eb3716ec9729e3f61674ef53306e0ac7119f626d93e01ec205fd79d30d7bd1dcede94530a6b1c094d6d2dacfd1089a99941ac76db009911a24011ad2bf4d',0,0,0);
INSERT INTO signin_person_authorization_floors(id,organization_id,person_id,minimum_revision,state,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000f01','019f0000-0000-7000-8000-000000000001','019f0000-0000-7000-8000-00000000b0b0',4,'active',0,0),
 ('019f0000-0000-7000-8000-000000000f02','019f0000-0000-7000-8000-000000000001','019f0000-0000-7000-8000-0000000a11ce',5,'active',0,0),
 ('019f0000-0000-7000-8000-000000000f03','019f0000-0000-7000-8000-000000000001','019f0000-0000-7000-8000-0000000000b0',6,'active',0,0);
INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000e01','019f0000-0000-7000-8000-00000000000a','019f0000-0000-7000-8000-00000000b0b0','workspace_manager','active',1,'creator','019f0000-0000-7000-8000-00000000b0b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z'),
 ('019f0000-0000-7000-8000-000000000e02','019f0000-0000-7000-8000-00000000000a','019f0000-0000-7000-8000-0000000a11ce','workspace_operator','active',1,'invite','019f0000-0000-7000-8000-00000000b0b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z'),
 ('019f0000-0000-7000-8000-000000000e03','019f0000-0000-7000-8000-00000000000b','019f0000-0000-7000-8000-0000000000b0','workspace_manager','active',1,'creator','019f0000-0000-7000-8000-0000000000b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-00000000aac0','Lab Mac','enrolled',1,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,end_reason,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,ended_at,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-00000000eeee','019f0000-0000-7000-8000-00000000eee1','019f0000-0000-7000-8000-00000000aac0','Lab Mac','[]','enrolled',NULL,'019f0000-0000-7000-8000-00000000b0b0','machine:enroll',0,'2026-12-10T10:00:00.000Z',NULL,NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at,allowance_generation) VALUES
 ('019f0000-0000-7000-8000-00000000a1a1','019f0000-0000-7000-8000-00000000aac0','019f0000-0000-7000-8000-00000000000a','active','019f0000-0000-7000-8000-00000000a1a2','person','2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z',2);
INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-00000000505e','session','2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z'),
 ('019f0000-0000-7000-8000-00000000b077','workspace_bot','2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,workspace_id,agent_program,session_kind,creator_kind,creator_actor_id,secret_hash,secret_binding_state,session_state,registered_at,settled_cause,settled_at,created_at,updated_at,current_machine_id,current_enrollment_id,current_agent_session_id) VALUES
 ('019f0000-0000-7000-8000-00000000505e','019f0000-0000-7000-8000-00000000aac0','019f0000-0000-7000-8000-00000000eeee','chat-1','019f0000-0000-7000-8000-00000000000a','claude','ordinary','operator',NULL,'hash','confirmed','active','2026-12-10T10:00:00.000Z',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z','019f0000-0000-7000-8000-00000000aac0','019f0000-0000-7000-8000-00000000eeee','chat-1');
INSERT INTO actor_workspace_bots(bot_id,workspace_id,display_name,harness_kind,bot_state,registered_by_person_id,revoked_by_person_id,revoked_at,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-00000000b077','019f0000-0000-7000-8000-00000000000a','Triage Bot','pi_durable','active','019f0000-0000-7000-8000-00000000b0b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
";

/// UUIDv7 ids from a counter: deterministic and never colliding with fixtures.
pub(super) struct CounterIds(AtomicU64);

impl IdSource for CounterIds {
    fn new_id(&self) -> uuid::Uuid {
        let next = self.0.fetch_add(1, Ordering::SeqCst);
        format!("01a00000-0000-7000-8000-{next:012x}")
            .parse()
            .unwrap()
    }
}

pub(super) struct World {
    pub store: SqliteCentral,
    pub ids: CounterIds,
    pub organization: OrganizationId,
}

pub(super) fn person(id: &str) -> PersonId {
    id.parse().unwrap()
}

pub(super) fn workspace(id: &str) -> WorkspaceId {
    id.parse().unwrap()
}

pub(super) fn at(offset_ms: i64) -> Timestamp {
    START.parse::<Timestamp>().unwrap() + chrono::Duration::milliseconds(offset_ms)
}

pub(super) fn tool(name: &str, revision: u32) -> McpToolDescriptor {
    McpToolDescriptor {
        tool_name: McpToolName::try_from(name).unwrap(),
        schema_revision: revision,
        input_schema: serde_json::json!({"type": "object"}),
        required_scopes: Vec::new(),
    }
}

pub(super) const MANAGER: CatalogAuthority = CatalogAuthority {
    manages_organization: true,
};

impl World {
    pub(super) async fn new() -> Self {
        let store = SqliteCentral::migrated().await;
        store.seed(SEED).await;
        Self {
            store,
            ids: CounterIds(AtomicU64::new(1)),
            organization: ORG.to_owned().try_into().unwrap(),
        }
    }

    pub(super) fn plane(&self) -> McpControlPlane<'_, SqliteCentral> {
        McpControlPlane::new(&self.store, &self.ids, &self.organization)
    }

    pub(super) fn person_caller(&self, id: &str, in_workspace: &str) -> VerifiedMcpCaller {
        VerifiedMcpCaller {
            workspace: workspace(in_workspace),
            identity: McpCallerIdentity::Person {
                person_id: person(id),
            },
        }
    }

    pub(super) fn session_caller(&self) -> VerifiedMcpCaller {
        VerifiedMcpCaller {
            workspace: workspace(W),
            identity: McpCallerIdentity::MachineSession {
                central_session_id: SESSION.parse().unwrap(),
                machine_id: MACHINE.parse().unwrap(),
                router_run_id: None,
            },
        }
    }

    pub(super) fn bot_caller(&self) -> VerifiedMcpCaller {
        VerifiedMcpCaller {
            workspace: workspace(W),
            identity: McpCallerIdentity::WorkspaceBot {
                bot_id: BOT.parse().unwrap(),
            },
        }
    }

    /// An org connector (`linear`) with `create_issue` (ask) and `list` tools.
    pub(super) async fn org_connector(&self) -> McpConnectorId {
        let reply = self
            .plane()
            .register_connector(
                &person(QUINN),
                MANAGER,
                ConnectorRegistration {
                    scope: ConnectorScope::Org {},
                    display_name: "Linear".into(),
                    endpoint_url: "https://mcp.linear.example/mcp".try_into().unwrap(),
                    backend_kind: McpBackendKind::RemoteMcp,
                    auth_mode: ConnectorAuthMode::Oauth2McpDcr,
                    defaults: ConnectorDefaults {
                        default_mode: ToolRuleMode::Ask,
                        per_tool: Default::default(),
                    },
                    org_hard_ceiling: None,
                    tools: McpToolDescriptors::try_from(vec![
                        tool("create_issue", 1),
                        tool("list", 1),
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

    /// Connect an account through the full ceremony saga.
    pub(super) async fn connect(
        &self,
        connector: &McpConnectorId,
        ownership: AccountOwnership,
        by: &str,
    ) -> McpAccountId {
        self.connect_as(connector, ownership, by, "sub").await
    }

    /// Connect an account whose provider reports `subject` (one upstream
    /// identity per connected account).
    pub(super) async fn connect_as(
        &self,
        connector: &McpConnectorId,
        ownership: AccountOwnership,
        by: &str,
        subject: &str,
    ) -> McpAccountId {
        let reply = self
            .plane()
            .start_account_connect(&person(by), MANAGER, connector, ownership, None, at(0))
            .await
            .unwrap();
        let McpPersonReply::CeremonyPrepared { ceremony } = reply else {
            panic!("{reply:?}")
        };
        let activated = self
            .plane()
            .activate_account(
                &ceremony.account_id,
                &ceremony.ceremony_id,
                0,
                1,
                subject,
                &[],
                &["api.linear.app".try_into().unwrap()],
                at(0),
            )
            .await
            .unwrap();
        assert!(
            matches!(activated, McpPortalReply::AccountActivated { .. }),
            "{activated:?}"
        );
        ceremony.account_id
    }

    /// Attach an org account under `alias` in W, as its Manager Quinn.
    pub(super) async fn attach_org(
        &self,
        connector: &McpConnectorId,
        account: &McpAccountId,
        alias: &str,
        policy: AttachmentSubjectPolicy,
    ) -> McpAttachmentId {
        self.attach_org_in(W, QUINN, connector, account, alias, policy)
            .await
    }

    /// Attach an org account under `alias` in `in_workspace`, as `by`.
    pub(super) async fn attach_org_in(
        &self,
        in_workspace: &str,
        by: &str,
        connector: &McpConnectorId,
        account: &McpAccountId,
        alias: &str,
        policy: AttachmentSubjectPolicy,
    ) -> McpAttachmentId {
        let reply = self
            .plane()
            .attach_connector(
                &person(by),
                super::AttachRequest {
                    workspace: workspace(in_workspace),
                    connector: connector.clone(),
                    binding: AttachmentBindingRequest::OrgShared {
                        account_id: account.clone(),
                    },
                    alias: alias.try_into().unwrap(),
                    ceiling: ToolRuleMode::Allow,
                    subject_policy: policy,
                    loading_mode: AttachmentLoadingMode::Direct,
                },
                at(0),
            )
            .await
            .unwrap();
        let McpPersonReply::Attachment { attachment } = reply else {
            panic!("{reply:?}")
        };
        attachment.attachment_id
    }

    /// Review tools through preview -> confirm as `by`.
    pub(super) async fn review(
        &self,
        attachment: &McpAttachmentId,
        by: &str,
        rules: &[(&str, ToolRuleSetting)],
    ) -> McpPersonReply {
        let requested = rules
            .iter()
            .map(|(name, setting)| RequestedToolRule {
                tool_name: McpToolName::try_from(*name).unwrap(),
                setting: setting.clone(),
            })
            .collect();
        let preview = self
            .plane()
            .preview_policy_change(&person(by), attachment, requested, at(1))
            .await
            .unwrap();
        let McpPersonReply::Proposal { proposal } = preview else {
            return preview;
        };
        self.plane()
            .confirm_policy_proposal(&person(by), &proposal.proposal_id, at(2))
            .await
            .unwrap()
    }
}
