//! V2 on real SQLite, catalog and policy side: C1 default-deny, private
//! connectors, per-workspace schema review (R2, R3), the E8 proposal CAS and
//! the ceremony-fenced connect saga (F03).
use super::test_fixtures::{ALICE, BOB, MANAGER, QUINN, W, W2, World, at, person, tool, workspace};
use super::{AttachRequest, ConnectorRegistration};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AttachmentBindingRequest, ConnectorDefaults, ConnectorScope,
    McpPersonRefusal, McpPersonReply, McpPortalRefusal, McpPortalReply, RequestedToolRule,
    ToolRuleSetting,
};
use serde_json::json;
use workspace_model::mcp_control_plane::{
    AccountCredentialState, AttachmentLoadingMode, AttachmentSubjectPolicy, ConnectorAuthMode,
    McpBackendKind, McpToolDescriptors, ToolRuleMode,
};

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

fn allow() -> ToolRuleSetting {
    ToolRuleSetting::Explicit {
        mode: ToolRuleMode::Allow,
    }
}

/// C1 / R2 / R3 / V2 case 4: nothing is visible before an attach; another
/// workspace's private connector never attaches; a changed tool fails closed
/// in every workspace until that workspace reviews it.
#[tokio::test]
async fn attachments_are_default_deny_and_schema_changes_fail_closed_per_workspace() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let alice = world.person_caller(ALICE, W);
    assert_eq!(
        world
            .plane()
            .evaluate_and_start(&alice, "linear__create_issue", json!({}), None, at(1))
            .await
            .unwrap()
            .reply,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::UnknownTool
        }
    );
    let account = world
        .connect(&connector, AccountOwnership::OrgShared {}, QUINN)
        .await;
    let attachment = world
        .attach_org(
            &connector,
            &account,
            "linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    world.review(&attachment, QUINN, &[("list", allow())]).await;
    assert!(matches!(
        world
            .plane()
            .evaluate_and_start(&alice, "linear__list", json!({}), None, at(3))
            .await
            .unwrap()
            .reply,
        McpPortalReply::Armed { .. }
    ));
    // Upstream changes `list` (S1 -> S2) and adds `archive`.
    let mut changed = tool("list", 1);
    changed.input_schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
    let updated = world
        .plane()
        .update_connector_tools(
            &person(QUINN),
            MANAGER,
            &connector,
            1,
            McpToolDescriptors::try_from(vec![
                tool("create_issue", 1),
                changed,
                tool("archive", 1),
            ])
            .unwrap(),
            at(4),
        )
        .await
        .unwrap();
    assert!(
        matches!(updated, McpPersonReply::Connector { .. }),
        "{updated:?}"
    );
    for exposed in ["linear__list", "linear__archive"] {
        assert_eq!(
            world
                .plane()
                .evaluate_and_start(&alice, exposed, json!({"x": exposed}), None, at(5))
                .await
                .unwrap()
                .reply,
            McpPortalReply::Refused {
                reason: McpPortalRefusal::Denied
            },
            "{exposed}"
        );
    }
    world.review(&attachment, QUINN, &[("list", allow())]).await;
    assert!(matches!(
        world
            .plane()
            .evaluate_and_start(&alice, "linear__list", json!({"y": 1}), None, at(6))
            .await
            .unwrap()
            .reply,
        McpPortalReply::Armed { .. }
    ));
    // Bob's W2 cannot see or attach W's private connector.
    let private = world
        .plane()
        .register_connector(
            &person(QUINN),
            MANAGER,
            ConnectorRegistration {
                scope: ConnectorScope::WorkspacePrivate {
                    workspace_id: workspace(W),
                },
                display_name: "Lab".into(),
                endpoint_url: "https://lab.example/mcp".try_into().unwrap(),
                backend_kind: McpBackendKind::RemoteMcp,
                auth_mode: ConnectorAuthMode::NoAuth,
                defaults: ConnectorDefaults {
                    default_mode: ToolRuleMode::Ask,
                    per_tool: Default::default(),
                },
                org_hard_ceiling: None,
                tools: McpToolDescriptors::try_from(vec![tool("run", 1)]).unwrap(),
            },
            at(7),
        )
        .await
        .unwrap();
    let McpPersonReply::Connector { connector: private } = private else {
        panic!()
    };
    let McpPersonReply::Connectors { connectors } = world
        .plane()
        .list_connectors(&person(BOB), None)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        connectors
            .iter()
            .all(|seen| seen.connector_id != private.connector_id)
    );
    let attempt = world
        .plane()
        .attach_connector(
            &person(BOB),
            AttachRequest {
                workspace: workspace(W2),
                connector: private.connector_id,
                binding: AttachmentBindingRequest::NoAuth {},
                alias: "lab".try_into().unwrap(),
                ceiling: ToolRuleMode::Allow,
                subject_policy: AttachmentSubjectPolicy::AllMembersAndMachines,
                loading_mode: AttachmentLoadingMode::Direct,
            },
            at(8),
        )
        .await
        .unwrap();
    assert_eq!(attempt, refused(McpPersonRefusal::NotPermitted));
}

/// E8 CAS: a proposal confirmed after its revision vector moved is
/// superseded with zero rule mutation; a non-manager cannot confirm.
#[tokio::test]
async fn a_stale_or_unauthorized_proposal_confirm_changes_nothing() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let account = world
        .connect(&connector, AccountOwnership::OrgShared {}, QUINN)
        .await;
    let attachment = world
        .attach_org(
            &connector,
            &account,
            "linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    let preview = world
        .plane()
        .preview_policy_change(
            &person(QUINN),
            &attachment,
            vec![RequestedToolRule {
                tool_name: "create_issue".try_into().unwrap(),
                setting: allow(),
            }],
            at(1),
        )
        .await
        .unwrap();
    let McpPersonReply::Proposal { proposal } = preview else {
        panic!("{preview:?}")
    };
    assert_eq!(
        world
            .plane()
            .confirm_policy_proposal(&person(ALICE), &proposal.proposal_id, at(2))
            .await
            .unwrap(),
        refused(McpPersonRefusal::NotPermitted)
    );
    world
        .plane()
        .set_attachment_ceiling(&person(QUINN), &attachment, ToolRuleMode::Ask, at(3))
        .await
        .unwrap();
    assert_eq!(
        world
            .plane()
            .confirm_policy_proposal(&person(QUINN), &proposal.proposal_id, at(4))
            .await
            .unwrap(),
        refused(McpPersonRefusal::StaleRevision)
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM workspace_tool_rules")
            .await,
        0
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_policy_proposals WHERE state='superseded'")
            .await,
        1
    );
    assert_eq!(
        world
            .store
            .count(
                "SELECT count(*) FROM permission_change_events WHERE event_kind='rule_confirmed'"
            )
            .await,
        0
    );
}

/// F03: a cancelled ceremony never activates; a disconnect invalidates it
/// even when its target equals the disconnect generation; a late completion
/// never undoes a newer connection.
#[tokio::test]
async fn the_connect_saga_fences_ceremonies_and_late_completions() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let account = world
        .connect(&connector, AccountOwnership::OrgShared {}, QUINN)
        .await;
    let plane = world.plane();
    let reconnect = plane
        .start_account_connect(
            &person(QUINN),
            MANAGER,
            &connector,
            AccountOwnership::OrgShared {},
            Some(&account),
            at(1),
        )
        .await
        .unwrap();
    let McpPersonReply::CeremonyPrepared { ceremony } = reconnect else {
        panic!()
    };
    assert_eq!(
        (
            ceremony.expected_prior_generation,
            ceremony.target_generation
        ),
        (1, 2)
    );
    plane
        .disconnect_account(&person(QUINN), MANAGER, &account, at(2))
        .await
        .unwrap();
    assert_eq!(
        plane
            .activate_account(
                &account,
                &ceremony.ceremony_id,
                1,
                2,
                "sub",
                &[],
                &[],
                at(3)
            )
            .await
            .unwrap(),
        McpPortalReply::Refused {
            reason: McpPortalRefusal::StaleOrCancelledCeremony
        }
    );
    assert!(matches!(
        plane.complete_disconnect(&account, 2, at(4)).await.unwrap(),
        McpPortalReply::DisconnectCompleted { .. }
    ));
    let again = plane
        .start_account_connect(
            &person(QUINN),
            MANAGER,
            &connector,
            AccountOwnership::OrgShared {},
            Some(&account),
            at(5),
        )
        .await
        .unwrap();
    let McpPersonReply::CeremonyPrepared { ceremony } = again else {
        panic!()
    };
    assert_eq!(
        plane
            .activate_account(
                &account,
                &ceremony.ceremony_id,
                2,
                3,
                "sub",
                &[],
                &[],
                at(6)
            )
            .await
            .unwrap(),
        McpPortalReply::AccountActivated {
            account_id: account.clone(),
            account_generation: 3,
            already_activated: false
        }
    );
    assert_eq!(
        plane
            .activate_account(
                &account,
                &ceremony.ceremony_id,
                2,
                3,
                "sub",
                &[],
                &[],
                at(7)
            )
            .await
            .unwrap(),
        McpPortalReply::AccountActivated {
            account_id: account.clone(),
            account_generation: 3,
            already_activated: true
        }
    );
    assert_eq!(
        plane.complete_disconnect(&account, 2, at(8)).await.unwrap(),
        McpPortalReply::Refused {
            reason: McpPortalRefusal::StaleDisconnectCompletion
        }
    );
}

/// MP-V4: Vault's credential health lands only on the current generation. A
/// stale or future generation is refused and leaves the stored health and
/// generation as they were; the current one records each state in turn.
#[tokio::test]
async fn credential_health_lands_only_on_the_current_generation() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let account = world
        .connect(&connector, AccountOwnership::OrgShared {}, QUINN)
        .await;
    let plane = world.plane();
    let McpPersonReply::CeremonyPrepared { ceremony } = plane
        .start_account_connect(
            &person(QUINN),
            MANAGER,
            &connector,
            AccountOwnership::OrgShared {},
            Some(&account),
            at(1),
        )
        .await
        .unwrap()
    else {
        panic!("reconnect not prepared")
    };
    assert!(matches!(
        plane
            .activate_account(
                &account,
                &ceremony.ceremony_id,
                1,
                2,
                "sub",
                &[],
                &[],
                at(2)
            )
            .await
            .unwrap(),
        McpPortalReply::AccountActivated {
            account_generation: 2,
            ..
        }
    ));
    let stored = async || {
        (
            world
                .store
                .text("SELECT credential_state FROM mcp_connected_accounts")
                .await,
            world
                .store
                .count("SELECT account_generation FROM mcp_connected_accounts")
                .await,
        )
    };
    assert_eq!(stored().await, ("active".to_owned(), 2));

    let refused = McpPortalReply::Refused {
        reason: McpPortalRefusal::AccountNotFound,
    };
    for (generation, health) in [
        (1, AccountCredentialState::Degraded),
        (1, AccountCredentialState::ReauthRequired),
        (3, AccountCredentialState::ReauthRequired),
    ] {
        assert_eq!(
            plane
                .project_credential_health(&account, generation, health, at(3))
                .await
                .unwrap(),
            refused,
            "{generation} {health:?}"
        );
        assert_eq!(stored().await, ("active".to_owned(), 2));
    }

    for (health, code) in [
        (AccountCredentialState::Degraded, "degraded"),
        (AccountCredentialState::ReauthRequired, "reauth_required"),
        (AccountCredentialState::Active, "active"),
    ] {
        assert_eq!(
            plane
                .project_credential_health(&account, 2, health, at(4))
                .await
                .unwrap(),
            McpPortalReply::CredentialHealthProjected {
                account_id: account.clone()
            }
        );
        assert_eq!(stored().await, (code.to_owned(), 2));
    }
}
