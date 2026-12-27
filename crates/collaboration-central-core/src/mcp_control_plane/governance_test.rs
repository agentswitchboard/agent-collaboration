//! V2 on real SQLite, people and approvals side: the D12 personal split and
//! auto-pause, F-35 visibility, and Workspace Bot provenance. Catalog and
//! policy scenarios are in `governance_policy_test`.
use super::AttachRequest;
use super::test_fixtures::{ALICE, BOT, QUINN, W, World, at, person, workspace};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, ApprovalListFilter, AttachmentBindingRequest, McpPersonRefusal,
    McpPersonReply, McpPortalRefusal, McpPortalReply, McpToolApprovalDecision, ToolRuleSetting,
};
use fleet_runtime_ports::IdSource;
use serde_json::json;
use workspace_model::mcp_control_plane::{
    AttachmentLoadingMode, AttachmentSubjectPolicy, GrantCeilingMode, GrantState, GrantSubjectKind,
    McpAttachmentId, McpToolApprovalId, PermissionChangeKind, ToolRuleMode,
};

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

/// Alice's personal Gmail-like integration in W, ceiling ask, bound by her.
pub(super) async fn personal_world() -> (World, McpAttachmentId) {
    let world = World::new().await;
    let connector = world.org_connector().await;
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
                ceiling: ToolRuleMode::Ask,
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
    let account = world
        .connect(
            &connector,
            AccountOwnership::PersonalOwnerOnly {
                owner_person_id: person(ALICE),
            },
            ALICE,
        )
        .await;
    // D12: the Manager can neither bind Alice's account nor loosen her rules.
    assert_eq!(
        world
            .plane()
            .bind_personal_account(&person(QUINN), &attachment.attachment_id, &account, at(1))
            .await
            .unwrap(),
        refused(McpPersonRefusal::NotPermitted)
    );
    assert_eq!(
        world
            .plane()
            .set_owner_personal_default(
                &person(QUINN),
                &attachment.attachment_id,
                ToolRuleMode::Allow,
                at(1)
            )
            .await
            .unwrap(),
        refused(McpPersonRefusal::NotPermitted)
    );
    assert_eq!(
        world
            .review(
                &attachment.attachment_id,
                QUINN,
                &[(
                    "create_issue",
                    ToolRuleSetting::Explicit {
                        mode: ToolRuleMode::Allow
                    }
                )]
            )
            .await,
        refused(McpPersonRefusal::NotPermitted)
    );
    assert!(matches!(
        world
            .plane()
            .bind_personal_account(&person(ALICE), &attachment.attachment_id, &account, at(1))
            .await
            .unwrap(),
        McpPersonReply::Attachment { .. }
    ));
    // Alice loosens her own default; the Manager's ask ceiling still caps it.
    world
        .plane()
        .set_owner_personal_default(
            &person(ALICE),
            &attachment.attachment_id,
            ToolRuleMode::Allow,
            at(1),
        )
        .await
        .unwrap();
    assert!(matches!(
        world
            .review(
                &attachment.attachment_id,
                ALICE,
                &[("create_issue", ToolRuleSetting::Inherit {})]
            )
            .await,
        McpPersonReply::Proposal { .. }
    ));
    (world, attachment.attachment_id)
}

pub(super) fn approval_id(reply: &McpPortalReply) -> McpToolApprovalId {
    let McpPortalReply::Pending { approval_id, .. } = reply else {
        panic!("{reply:?}")
    };
    approval_id.clone()
}

/// F-35: Manager Q (also the Mac's owner) is excluded from Alice's personal
/// approval on list, read and decide; only Alice decides it.
#[tokio::test]
async fn a_personal_approval_is_visible_and_decidable_only_by_its_owner() {
    let (world, _) = personal_world().await;
    let plane = world.plane();
    let started = plane
        .evaluate_and_start(
            &world.session_caller(),
            "personal_gmail__create_issue",
            json!({"to": "x"}),
            None,
            at(10),
        )
        .await
        .unwrap();
    let approval = approval_id(&started.reply);
    let card = started.raised.unwrap();
    assert_eq!(card.required_approver_person_id, Some(person(ALICE)));
    assert!(
        !plane.may_see_card(&person(QUINN), &card).await.unwrap(),
        "F-35 card visibility predicate excludes Q"
    );
    assert!(plane.may_see_card(&person(ALICE), &card).await.unwrap());
    let McpPersonReply::Approvals { approvals, .. } = plane
        .list_tool_approvals(
            &person(QUINN),
            None,
            ApprovalListFilter::All,
            None,
            50,
            at(11),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(approvals.is_empty());
    assert_eq!(
        plane
            .read_tool_approval_card(&person(QUINN), &approval)
            .await
            .unwrap(),
        refused(McpPersonRefusal::NotPermitted)
    );
    assert_eq!(
        plane
            .decide_tool_approval(
                &person(QUINN),
                &approval,
                McpToolApprovalDecision::Approve,
                at(11)
            )
            .await
            .unwrap(),
        refused(McpPersonRefusal::NotPermitted)
    );
    let McpPersonReply::Approvals { approvals, .. } = plane
        .list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::All,
            None,
            50,
            at(11),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(approvals.len(), 1);
    assert!(matches!(
        plane
            .decide_tool_approval(
                &person(ALICE),
                &approval,
                McpToolApprovalDecision::Approve,
                at(12)
            )
            .await
            .unwrap(),
        McpPersonReply::Approval { .. }
    ));
}

/// D12: when Alice leaves W her personal attachment pauses in that same batch,
/// and her calls stop at once even before that.
#[tokio::test]
async fn an_owner_leaving_pauses_the_personal_attachment() {
    let (world, attachment) = personal_world().await;
    world.store.seed("UPDATE workspace_members SET state='removed',removed_at='2026-12-10T10:00:00.050Z',removed_by_person_id='019f0000-0000-7000-8000-00000000b0b0' WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'").await;
    assert_eq!(
        world
            .plane()
            .evaluate_and_start(
                &world.session_caller(),
                "personal_gmail__create_issue",
                json!({}),
                None,
                at(60)
            )
            .await
            .unwrap()
            .reply,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::NotPermitted
        }
    );
    let statements = super::plan_owner_left_autopause(
        &world.store,
        &workspace(W),
        &person(ALICE),
        &mut || Ok(world.ids.new_id().to_string().parse().unwrap()),
        at(61),
    )
    .await
    .unwrap();
    assert_eq!(statements.len(), 2);
    assert_eq!(
        world.plane().commit(statements).await.unwrap(),
        super::control_plane::Committed::Applied
    );
    assert_eq!(
        world
            .store
            .text(&format!(
                "SELECT state FROM workspace_mcp_attachments WHERE attachment_id='{attachment}'"
            ))
            .await,
        "paused"
    );
    assert_eq!(
        world.store.count("SELECT count(*) FROM permission_change_events WHERE event_kind='owner_left_autopaused' AND actor_kind='system'").await,
        1
    );
    let history = super::workspace_policy_rows::read_permission_history(&world.store, &attachment)
        .await
        .unwrap();
    assert_eq!(
        history,
        [
            (PermissionChangeKind::Attach, Some(person(QUINN))),
            (PermissionChangeKind::BindAccount, Some(person(ALICE))),
            (
                PermissionChangeKind::OwnerDefaultUpdated,
                Some(person(ALICE))
            ),
            (PermissionChangeKind::RuleConfirmed, Some(person(ALICE))),
            (PermissionChangeKind::OwnerLeftAutopaused, None),
        ],
        "every refused Manager change left no history"
    );
}

/// D11 / D15: a Workspace Bot is default-deny; once granted, its approval
/// carries no requester person, and any ApproveToolCalls member decides it.
#[tokio::test]
async fn a_granted_bot_raises_an_approval_with_no_person() {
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
    world
        .review(
            &attachment,
            QUINN,
            &[("create_issue", ToolRuleSetting::Inherit {})],
        )
        .await;
    let plane = world.plane();
    let bot = world.bot_caller();
    assert_eq!(
        plane
            .evaluate_and_start(&bot, "linear__create_issue", json!({}), None, at(10))
            .await
            .unwrap()
            .reply,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::NotPermitted
        }
    );
    let McpPortalReply::Tools { tools } = plane.list_tools(&bot).await.unwrap() else {
        panic!()
    };
    assert!(tools.is_empty());
    plane
        .set_subject_grant(
            &person(QUINN),
            &attachment,
            GrantSubjectKind::WorkspaceBot,
            BOT,
            GrantCeilingMode::Inherit,
            GrantState::Active,
            at(5),
        )
        .await
        .unwrap();
    let approval = approval_id(
        &plane
            .evaluate_and_start(&bot, "linear__create_issue", json!({}), None, at(10))
            .await
            .unwrap()
            .reply,
    );
    assert_eq!(
        world.store.count("SELECT count(*) FROM durable_action_approvals WHERE kind='mcp_tool_call' AND requester_person_id IS NULL AND requester_org_revision IS NULL").await,
        1
    );
    assert!(matches!(
        plane
            .decide_tool_approval(
                &person(ALICE),
                &approval,
                McpToolApprovalDecision::Decline,
                at(11)
            )
            .await
            .unwrap(),
        McpPersonReply::Approval { .. }
    ));
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='not_dispatched'")
            .await,
        1
    );
}
