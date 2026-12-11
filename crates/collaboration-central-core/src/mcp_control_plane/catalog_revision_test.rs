//! E2/E5/E8 on real SQLite, revision side: Central issues every tool's schema
//! revision so a removed-and-reintroduced tool can never match an earlier
//! review (F1); one workspace's review never reviews another's; a catalog edit
//! between preview and confirm stales the confirm with zero mutation; and
//! competing confirms commit exactly one rule and one history row.
use super::VerifiedMcpCaller;
use super::test_fixtures::{ALICE, BOB, MANAGER, QUINN, W, W2, World, at, person, tool};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, ConnectorView, McpPersonRefusal, McpPersonReply, McpPortalRefusal,
    McpPortalReply, RequestedToolRule, ToolRuleSetting,
};
use serde_json::json;
use workspace_model::mcp_control_plane::{
    AttachmentSubjectPolicy, McpAttachmentId, McpConnectorId, McpPolicyProposalId,
    McpToolDescriptor, McpToolDescriptors, McpToolName, ToolRuleMode,
};

fn explicit(mode: ToolRuleMode) -> ToolRuleSetting {
    ToolRuleSetting::Explicit { mode }
}

fn refused(reason: McpPortalRefusal) -> McpPortalReply {
    McpPortalReply::Refused { reason }
}

fn changed_schema(name: &str) -> McpToolDescriptor {
    let mut changed = tool(name, 1);
    changed.input_schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
    changed
}

/// One call of `exposed` by `caller`, with arguments unique to `n`.
async fn call(world: &World, caller: &VerifiedMcpCaller, exposed: &str, n: i64) -> McpPortalReply {
    world
        .plane()
        .evaluate_and_start(caller, exposed, json!({"n": n}), None, at(100 + n))
        .await
        .unwrap()
        .reply
}

async fn update_tools(
    world: &World,
    connector: &McpConnectorId,
    expected_catalog_revision: i64,
    tools: Vec<McpToolDescriptor>,
) -> ConnectorView {
    let reply = world
        .plane()
        .update_connector_tools(
            &person(QUINN),
            MANAGER,
            connector,
            expected_catalog_revision,
            McpToolDescriptors::try_from(tools).unwrap(),
            at(50),
        )
        .await
        .unwrap();
    let McpPersonReply::Connector { connector } = reply else {
        panic!("{reply:?}")
    };
    *connector
}

fn schema_revision(connector: &ConnectorView, name: &str) -> u32 {
    connector
        .tools
        .find(&McpToolName::try_from(name).unwrap())
        .unwrap()
        .schema_revision
}

/// The org `linear` connector attached in W, with its connector id.
async fn linear_in_w(world: &World) -> (McpConnectorId, McpAttachmentId) {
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
    (connector, attachment)
}

/// F1: `list` is reviewed at S1, removed upstream, then reintroduced (with a
/// changed schema, and separately with the same schema). Central gives it the
/// reintroducing update's catalog revision, so W's old review never matches:
/// it is denied until W reviews it again. `create_issue`, unchanged
/// throughout, keeps its revision and its review.
#[tokio::test]
async fn a_removed_then_reintroduced_tool_is_denied_until_reviewed_again() {
    for schema_changed in [true, false] {
        let world = World::new().await;
        let (connector, attachment) = linear_in_w(&world).await;
        world
            .review(
                &attachment,
                QUINN,
                &[
                    ("list", explicit(ToolRuleMode::Allow)),
                    ("create_issue", explicit(ToolRuleMode::Allow)),
                ],
            )
            .await;
        let alice = world.person_caller(ALICE, W);
        assert!(matches!(
            call(&world, &alice, "linear__list", 1).await,
            McpPortalReply::Armed { .. }
        ));
        let removed = update_tools(&world, &connector, 1, vec![tool("create_issue", 1)]).await;
        assert_eq!(removed.catalog_revision, 2);
        assert_eq!(
            call(&world, &alice, "linear__list", 2).await,
            refused(McpPortalRefusal::UnknownTool)
        );
        let returning = if schema_changed {
            changed_schema("list")
        } else {
            tool("list", 1)
        };
        let reintroduced = update_tools(
            &world,
            &connector,
            2,
            vec![tool("create_issue", 1), returning],
        )
        .await;
        assert_eq!(
            call(&world, &alice, "linear__list", 3).await,
            refused(McpPortalRefusal::Denied),
            "schema changed: {schema_changed}"
        );
        assert_eq!(reintroduced.catalog_revision, 3);
        assert_eq!(
            schema_revision(&reintroduced, "list"),
            3,
            "a reintroduced tool takes its update's catalog revision"
        );
        assert_eq!(schema_revision(&reintroduced, "create_issue"), 1);
        assert!(matches!(
            call(&world, &alice, "linear__create_issue", 4).await,
            McpPortalReply::Armed { .. }
        ));
        world
            .review(
                &attachment,
                QUINN,
                &[("list", explicit(ToolRuleMode::Allow))],
            )
            .await;
        assert!(matches!(
            call(&world, &alice, "linear__list", 5).await,
            McpPortalReply::Armed { .. }
        ));
    }
}

/// V2.4: the same org connector attached in W and W2 at S1, both reviewed.
/// S1 -> S2 denies both; W's E8 review lets W call again while W2, whose rule
/// still names S1, stays denied until W2 reviews.
#[tokio::test]
async fn one_workspace_review_never_reviews_another_workspace() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let account = world
        .connect(&connector, AccountOwnership::OrgShared {}, QUINN)
        .await;
    let in_w = world
        .attach_org(
            &connector,
            &account,
            "linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    let in_w2 = world
        .attach_org_in(
            W2,
            BOB,
            &connector,
            &account,
            "linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    world
        .review(&in_w, QUINN, &[("list", explicit(ToolRuleMode::Allow))])
        .await;
    world
        .review(&in_w2, BOB, &[("list", explicit(ToolRuleMode::Allow))])
        .await;
    let alice = world.person_caller(ALICE, W);
    let bob = world.person_caller(BOB, W2);
    for (caller, n) in [(&alice, 1), (&bob, 2)] {
        assert!(matches!(
            call(&world, caller, "linear__list", n).await,
            McpPortalReply::Armed { .. }
        ));
    }
    let s2 = update_tools(
        &world,
        &connector,
        1,
        vec![tool("create_issue", 1), changed_schema("list")],
    )
    .await;
    assert_eq!(schema_revision(&s2, "list"), 2);
    for (caller, n) in [(&alice, 3), (&bob, 4)] {
        assert_eq!(
            call(&world, caller, "linear__list", n).await,
            refused(McpPortalRefusal::Denied)
        );
    }
    world
        .review(&in_w, QUINN, &[("list", explicit(ToolRuleMode::Allow))])
        .await;
    assert!(matches!(
        call(&world, &alice, "linear__list", 5).await,
        McpPortalReply::Armed { .. }
    ));
    assert_eq!(
        call(&world, &bob, "linear__list", 6).await,
        refused(McpPortalRefusal::Denied),
        "W's review never touched W2's rule"
    );
    assert_eq!(
        world
            .store
            .count(&format!(
                "SELECT count(*) FROM workspace_tool_rules WHERE attachment_id='{in_w2}' AND tool_name='list' AND reviewed_tool_schema_revision=1"
            ))
            .await,
        1
    );
    world
        .review(&in_w2, BOB, &[("list", explicit(ToolRuleMode::Allow))])
        .await;
    assert!(matches!(
        call(&world, &bob, "linear__list", 7).await,
        McpPortalReply::Armed { .. }
    ));
}

async fn preview(
    world: &World,
    attachment: &McpAttachmentId,
    mode: ToolRuleMode,
) -> McpPolicyProposalId {
    let reply = world
        .plane()
        .preview_policy_change(
            &person(QUINN),
            attachment,
            vec![RequestedToolRule {
                tool_name: "list".try_into().unwrap(),
                setting: explicit(mode),
            }],
            at(1),
        )
        .await
        .unwrap();
    let McpPersonReply::Proposal { proposal } = reply else {
        panic!("{reply:?}")
    };
    proposal.proposal_id
}

async fn confirm(world: &World, proposal: &McpPolicyProposalId) -> McpPersonReply {
    world
        .plane()
        .confirm_policy_proposal(&person(QUINN), proposal, at(2))
        .await
        .unwrap()
}

async fn rule_writes(world: &World) -> (i64, i64) {
    (
        world
            .store
            .count("SELECT count(*) FROM workspace_tool_rules")
            .await,
        world
            .store
            .count(
                "SELECT count(*) FROM permission_change_events WHERE event_kind='rule_confirmed'",
            )
            .await,
    )
}

/// E8: a connector catalog edit (here a new upstream tool: no reviewed tool
/// changes) between preview and confirm stales the confirm, whether it lands
/// before the confirm reads or inside the window after its reads and before
/// its commit. Zero rules, zero history, policy revision unmoved.
#[tokio::test]
async fn a_catalog_edit_between_preview_and_confirm_stales_it_with_no_mutation() {
    for inside_the_window in [false, true] {
        let world = World::new().await;
        let (connector, attachment) = linear_in_w(&world).await;
        let proposal = preview(&world, &attachment, ToolRuleMode::Allow).await;
        let edit = async {
            let edited = update_tools(
                &world,
                &connector,
                1,
                vec![tool("create_issue", 1), tool("list", 1), tool("archive", 1)],
            )
            .await;
            assert_eq!(edited.catalog_revision, 2);
            assert_eq!(schema_revision(&edited, "list"), 1);
        };
        let reply = if inside_the_window {
            world
                .store
                .interleaved(confirm(&world, &proposal), edit)
                .await
        } else {
            edit.await;
            confirm(&world, &proposal).await
        };
        assert_eq!(
            reply,
            McpPersonReply::Refused {
                reason: McpPersonRefusal::StaleRevision
            },
            "inside the window: {inside_the_window}"
        );
        assert_eq!(rule_writes(&world).await, (0, 0));
        assert_eq!(
            world
                .store
                .count("SELECT workspace_policy_revision FROM workspace_mcp_attachments")
                .await,
            1
        );
        assert_eq!(
            world
                .store
                .count("SELECT count(*) FROM mcp_policy_proposals WHERE state='accepted'")
                .await,
            0
        );
    }
}

/// E8: two confirms race on one database: the second commits inside the
/// first's window. Exactly one rule and one history row; the loser is stale.
/// Run for one proposal confirmed twice and for two proposals previewed on
/// the same revision vector (the winner's mode is the only one written).
#[tokio::test]
async fn competing_confirms_commit_exactly_one_rule_and_one_history_row() {
    for two_proposals in [false, true] {
        let world = World::new().await;
        let (_, attachment) = linear_in_w(&world).await;
        let held = preview(&world, &attachment, ToolRuleMode::Allow).await;
        let winner = if two_proposals {
            preview(&world, &attachment, ToolRuleMode::Deny).await
        } else {
            held.clone()
        };
        let competitor = async {
            let won = confirm(&world, &winner).await;
            assert!(matches!(won, McpPersonReply::Proposal { .. }), "{won:?}");
        };
        let lost = world
            .store
            .interleaved(confirm(&world, &held), competitor)
            .await;
        assert_eq!(
            lost,
            McpPersonReply::Refused {
                reason: McpPersonRefusal::StaleRevision
            },
            "two proposals: {two_proposals}"
        );
        assert_eq!(rule_writes(&world).await, (1, 1));
        assert_eq!(
            world
                .store
                .count("SELECT workspace_policy_revision FROM workspace_mcp_attachments")
                .await,
            2
        );
        assert_eq!(
            world
                .store
                .text("SELECT explicit_mode FROM workspace_tool_rules")
                .await,
            if two_proposals { "deny" } else { "allow" }
        );
    }
}
