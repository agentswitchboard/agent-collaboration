//! Stored rows are held to what their writers may store, on real SQLite and
//! through the plane's own calls. A tool approval's F-35 pin must match the
//! account it was raised on; every change a stored proposal carries must be a
//! rule Central may write; a grant's subject must parse as its kind's id.
//! Each damaged row reads as corrupt; the undamaged row is the control.
use super::call_fixtures::{org_world, pending};
use super::governance_test::{approval_id, personal_world};
use super::proposal_rows::read_proposal;
use super::test_fixtures::{ALICE, BOT, MANAGER, QUINN, W, World, at, person, workspace};
use central_link_protocol::mcp_control_plane_rpc::{
    McpPersonOp, McpPersonRefusal, McpPersonReply, RequestedToolRule, ToolRuleChange,
    ToolRuleSetting, ToolRuleView,
};
use central_storage::StoreFailure;
use serde_json::json;
use workspace_model::mcp_control_plane::{
    GrantCeilingMode, GrantState, GrantSubjectKind, McpAttachmentId, McpToolName, ToolRuleMode,
};

const OPERATION: &str = "019f0000-0000-7000-8000-0000000d0101";
const QUINN_ID: &str = "'019f0000-0000-7000-8000-00000000b0b0'";
const ALICE_ID: &str = "'019f0000-0000-7000-8000-0000000a11ce'";

async fn run(
    world: &World,
    who: &str,
    operation: McpPersonOp,
) -> Result<McpPersonReply, StoreFailure> {
    world
        .plane()
        .execute_person_op(&person(who), MANAGER, operation, at(20))
        .await
}

fn is_corrupt(answer: &Result<McpPersonReply, StoreFailure>) -> bool {
    matches!(answer, Err(StoreFailure::Corrupt { .. }))
}

async fn only_attachment(world: &World) -> McpAttachmentId {
    world
        .store
        .text("SELECT attachment_id FROM workspace_mcp_attachments")
        .await
        .parse()
        .unwrap()
}

#[tokio::test]
async fn poll_refuses_a_legacy_or_malformed_stored_token_hash()
-> Result<(), Box<dyn std::error::Error>> {
    let world = org_world().await;
    let plane = world.plane();
    let call = pending(
        &plane
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(10),
            )
            .await?
            .reply,
    );

    let stored = world
        .store
        .text("SELECT poll_token_hash FROM mcp_operations")
        .await;
    if stored.len() != 128 {
        return Err("expected a full poll token digest".into());
    }
    if !matches!(
        plane
            .poll_decision(&call.operation, &call.token, at(11))
            .await?,
        central_link_protocol::mcp_control_plane_rpc::McpPortalReply::Pending { .. }
    ) {
        return Err("the valid token should still be pending".into());
    }
    for invalid in ["a".repeat(64), "A".repeat(128), "z".repeat(128)] {
        world
            .store
            .seed(&format!(
                "UPDATE mcp_operations SET poll_token_hash='{invalid}'"
            ))
            .await;
        if !matches!(
            plane
                .poll_decision(&call.operation, &call.token, at(11))
                .await,
            Err(StoreFailure::Corrupt { .. })
        ) {
            return Err("malformed poll token hash must be reported as corrupt".into());
        }
    }
    Ok(())
}

fn set_pin(value: &str) -> String {
    format!("UPDATE mcp_tool_approval_details SET required_approver_person_id={value}")
}

/// A personal approval whose pin is missing or names someone other than the
/// account's owner, and an org approval that names anyone, read as corrupt:
/// a damaged pin never falls through to the ordinary `ApproveToolCalls` gate.
#[tokio::test]
async fn a_tool_approval_whose_pin_disagrees_with_its_account_reads_as_corrupt() {
    let (world, _) = personal_world().await;
    let started = world
        .plane()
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
    let read = || McpPersonOp::ReadMcpToolApproval {
        approval_id: approval.clone(),
    };
    assert!(matches!(
        run(&world, ALICE, read()).await,
        Ok(McpPersonReply::Approval { .. })
    ));
    for damaged in ["NULL", QUINN_ID] {
        world.store.seed(&set_pin(damaged)).await;
        assert!(is_corrupt(&run(&world, ALICE, read()).await), "{damaged}");
    }
    world.store.seed(&set_pin(ALICE_ID)).await;
    assert!(matches!(
        run(&world, ALICE, read()).await,
        Ok(McpPersonReply::Approval { .. })
    ));

    let world = org_world().await;
    let call = pending(
        &world
            .plane()
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(1),
            )
            .await
            .unwrap()
            .reply,
    );
    let read = || McpPersonOp::ReadMcpToolApproval {
        approval_id: call.approval.clone(),
    };
    assert!(matches!(
        run(&world, ALICE, read()).await,
        Ok(McpPersonReply::Approval { .. })
    ));
    world.store.seed(&set_pin(ALICE_ID)).await;
    assert!(is_corrupt(&run(&world, ALICE, read()).await));
}

/// A stored proposal carrying the reserved `auto_decide`, an unreviewed
/// revision, or a side that names another tool reads as corrupt, so a
/// confirm never writes it; restored, the same proposal confirms.
#[tokio::test]
async fn a_stored_proposal_with_an_unwritable_change_reads_as_corrupt() {
    let world = org_world().await;
    let attachment = only_attachment(&world).await;
    let preview = world
        .plane()
        .preview_policy_change(
            &person(QUINN),
            &attachment,
            vec![RequestedToolRule {
                tool_name: McpToolName::try_from("list").unwrap(),
                setting: ToolRuleSetting::Explicit {
                    mode: ToolRuleMode::Ask,
                },
            }],
            at(3),
        )
        .await
        .unwrap();
    let McpPersonReply::Proposal { proposal } = preview else {
        panic!("{preview:?}")
    };
    let id = proposal.proposal_id.clone();
    assert_eq!(
        read_proposal(&world.store, &id).await.unwrap().as_ref(),
        Some(&proposal)
    );
    let store_changes = |damage: fn(&mut ToolRuleChange)| {
        let mut changes = proposal.changes.clone();
        damage(&mut changes[0]);
        format!(
            "UPDATE mcp_policy_proposals SET proposed_diff_json='{}'",
            serde_json::to_string(&changes).unwrap()
        )
    };
    let confirm = || McpPersonOp::ConfirmPolicyProposal {
        operation_id: OPERATION.parse().unwrap(),
        proposal_id: id.clone(),
    };
    let damages: [fn(&mut ToolRuleChange); 4] = [
        |change| {
            change.after.setting = ToolRuleSetting::Explicit {
                mode: ToolRuleMode::AutoDecide,
            };
        },
        |change| change.after.reviewed_tool_schema_revision = 0,
        |change| change.after.tool_name = McpToolName::try_from("create_issue").unwrap(),
        |change| {
            change.before = Some(ToolRuleView {
                tool_name: change.tool_name.clone(),
                setting: ToolRuleSetting::Inherit {},
                reviewed_tool_schema_revision: 0,
            });
        },
    ];
    for (case, damage) in damages.into_iter().enumerate() {
        world.store.seed(&store_changes(damage)).await;
        assert!(
            matches!(
                read_proposal(&world.store, &id).await,
                Err(StoreFailure::Corrupt { .. })
            ),
            "case {case}"
        );
        assert!(
            is_corrupt(&run(&world, QUINN, confirm()).await),
            "case {case}"
        );
    }
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM workspace_tool_rules WHERE tool_name='list' AND explicit_mode='allow'")
            .await,
        1,
        "no damaged confirm wrote a rule"
    );
    world.store.seed(&store_changes(|_| {})).await;
    assert!(matches!(
        run(&world, QUINN, confirm()).await,
        Ok(McpPersonReply::Proposal { .. })
    ));
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM workspace_tool_rules WHERE tool_name='list' AND explicit_mode='ask'")
            .await,
        1
    );
}

/// A grant whose subject id does not parse as its kind's id is refused when
/// requested and reads as corrupt when stored.
#[tokio::test]
async fn a_grant_whose_subject_is_not_its_kinds_id_reads_as_corrupt() {
    let world = org_world().await;
    let attachment = only_attachment(&world).await;
    let grant = |subject_id: &str| McpPersonOp::SetSubjectGrant {
        operation_id: OPERATION.parse().unwrap(),
        attachment_id: attachment.clone(),
        subject_kind: GrantSubjectKind::WorkspaceBot,
        subject_id: subject_id.into(),
        ceiling: GrantCeilingMode::Ask,
        state: GrantState::Active,
    };
    assert_eq!(
        run(&world, QUINN, grant("triage-bot")).await.unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::InvalidRequest
        }
    );
    assert!(matches!(
        run(&world, QUINN, grant(BOT)).await,
        Ok(McpPersonReply::SubjectGrant { .. })
    ));
    let read = || McpPersonOp::ReadWorkspaceMcp {
        workspace_id: workspace(W),
    };
    assert!(matches!(
        run(&world, QUINN, read()).await,
        Ok(McpPersonReply::WorkspaceMcp { .. })
    ));
    for damaged in ["triage-bot", ""] {
        world
            .store
            .seed(&format!(
                "UPDATE workspace_mcp_subject_grants SET subject_id='{damaged}'"
            ))
            .await;
        assert!(is_corrupt(&run(&world, QUINN, read()).await), "{damaged:?}");
    }
}

#[tokio::test]
async fn only_session_approvals_require_a_positive_attachment_generation() {
    for session in [true, false] {
        let world = org_world().await;
        let caller = if session {
            world.session_caller()
        } else {
            world.person_caller(ALICE, W)
        };
        let call = pending(
            &world
                .plane()
                .evaluate_and_start(&caller, "linear__create_issue", json!({}), None, at(1))
                .await
                .unwrap()
                .reply,
        );
        let read = || super::tool_approval_rows::read_tool_approval(&world.store, &call.approval);
        let saved = read().await.unwrap().unwrap();
        assert_eq!(saved.revisions.attachment_generation, session.then_some(1));
        let invalid = if session {
            &[
                "json_remove(admission_revisions_json,'$.attachmentGeneration')",
                "json_set(admission_revisions_json,'$.attachmentGeneration',0)",
                "json_set(admission_revisions_json,'$.attachmentGeneration',-1)",
            ][..]
        } else {
            &["json_set(admission_revisions_json,'$.attachmentGeneration',1)"][..]
        };
        for expression in invalid {
            world
                .store
                .seed(&format!(
                    "UPDATE mcp_tool_approval_details SET admission_revisions_json={expression}"
                ))
                .await;
            assert_eq!(
                read().await,
                Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                    "mcp_tool_approval_details.admission_revisions_json"
                ))
            );
        }
    }
}

#[tokio::test]
async fn a_zero_live_attachment_generation_is_corrupt_before_dispatch() {
    let world = org_world().await;
    world
        .store
        .seed("UPDATE actor_machine_sessions SET attachment_generation=0")
        .await;
    let result = world
        .plane()
        .evaluate_and_start(
            &world.session_caller(),
            "linear__list",
            json!({}),
            None,
            at(1),
        )
        .await;
    assert_eq!(
        result,
        Err(fleet_runtime_ports::workspace_decode_error::corrupt(
            "actor_machine_sessions.attachment_generation"
        ))
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations")
            .await,
        0
    );
}
