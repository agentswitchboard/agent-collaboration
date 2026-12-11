//! Tool-call scenario helpers over the `test_fixtures` world: an org `linear`
//! attachment in W whose `create_issue` asks and `list` allows, the pending
//! reply's handles, and a person's approve.
use super::test_fixtures::{QUINN, World, at, person};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, McpPersonReply, McpPortalReply, McpToolApprovalDecision, ToolRuleSetting,
};
use workspace_model::mcp_control_plane::{
    AttachmentSubjectPolicy, McpOperationId, McpToolApprovalId, ToolRuleMode,
};

/// A Router envelope key.
pub(super) const KEY: &str = "019f0000-0000-7000-8000-0000000c0001";

/// What a pending call reply hands its caller.
pub(super) struct Pending {
    pub operation: McpOperationId,
    pub approval: McpToolApprovalId,
    pub token: String,
}

pub(super) fn pending(reply: &McpPortalReply) -> Pending {
    let McpPortalReply::Pending {
        operation_id,
        approval_id,
        central_poll_token,
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    Pending {
        operation: operation_id.clone(),
        approval: approval_id.clone(),
        token: central_poll_token.clone(),
    }
}

/// An org `linear` attachment in W whose `create_issue` asks and `list` allows.
pub(super) async fn org_world() -> World {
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
    let reviewed = world
        .review(
            &attachment,
            QUINN,
            &[
                ("create_issue", ToolRuleSetting::Inherit {}),
                (
                    "list",
                    ToolRuleSetting::Explicit {
                        mode: ToolRuleMode::Allow,
                    },
                ),
            ],
        )
        .await;
    assert!(
        matches!(reviewed, McpPersonReply::Proposal { .. }),
        "{reviewed:?}"
    );
    world
}

pub(super) async fn approve(
    world: &World,
    approval: &McpToolApprovalId,
    by: &str,
    now: i64,
) -> McpPersonReply {
    world
        .plane()
        .decide_tool_approval(
            &person(by),
            approval,
            McpToolApprovalDecision::Approve,
            at(now),
        )
        .await
        .unwrap()
}
