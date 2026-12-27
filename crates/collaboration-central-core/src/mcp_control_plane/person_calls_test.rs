//! The `/ws/web` wire operations on real SQLite: F-35 holds through
//! `execute_person_op` even for an Org Manager whose link carries the org
//! settings permission; a member without `ApproveToolCalls` decides nothing;
//! and a write retried after a lost answer replays its committed answer
//! through the organization request log (DA-R7) instead of applying twice,
//! but only to a caller who still holds the authority to make it fresh.
use super::CatalogAuthority;
use super::call_fixtures::{Pending, org_world, pending};
use super::governance_test::{approval_id, personal_world};
use super::test_fixtures::{ALICE, BOT, QUINN, W, World, at, person, tool, workspace};
use central_link_protocol::mcp_control_plane_rpc::{
    ApprovalListFilter, ConnectorDefaults, ConnectorScope, McpPersonOp, McpPersonRefusal,
    McpPersonReply, McpToolApprovalDecision,
};
use central_storage::StoreFailure;
use fleet_workspace_access::ActorIdentityPlan;
use serde_json::json;
use workspace_model::mcp_control_plane::{
    ConnectorAuthMode, GrantCeilingMode, GrantState, GrantSubjectKind, McpAttachmentId,
    McpBackendKind, McpToolDescriptors, ToolRuleMode,
};

const ORG_MANAGER: CatalogAuthority = CatalogAuthority {
    manages_organization: true,
};
const OPERATION: &str = "019f0000-0000-7000-8000-0000000d0001";
const RETRIED: &str = "019f0000-0000-7000-8000-0000000d0002";
/// The request-log actors the person link plans for Quinn and Alice.
const QUINN_ACTOR: &str = "019f0000-0000-7000-8000-0000000ac701";
const ALICE_ACTOR: &str = "019f0000-0000-7000-8000-0000000ac702";
/// A Workspace Member (no `ApproveToolCalls`) in W.
const CARA: &str = "019f0000-0000-7000-8000-0000000ca7a0";

fn actor(id: &str) -> ActorIdentityPlan {
    ActorIdentityPlan {
        actor: id.parse().unwrap(),
        statements: Vec::new(),
    }
}

fn register(operation: &str, display_name: &str) -> McpPersonOp {
    McpPersonOp::RegisterConnector {
        operation_id: operation.parse().unwrap(),
        scope: ConnectorScope::Org {},
        display_name: display_name.into(),
        endpoint_url: "https://mcp.linear.example/mcp".try_into().unwrap(),
        backend_kind: McpBackendKind::RemoteMcp,
        auth_mode: ConnectorAuthMode::Oauth2McpDcr,
        defaults: ConnectorDefaults {
            default_mode: ToolRuleMode::Ask,
            per_tool: Default::default(),
        },
        org_hard_ceiling: None,
        tools: McpToolDescriptors::try_from(vec![tool("list", 1)]).unwrap(),
    }
}

async fn write(
    world: &World,
    who: &str,
    actor_id: &str,
    operation: McpPersonOp,
) -> Result<McpPersonReply, StoreFailure> {
    world
        .plane()
        .execute_person_write(
            &person(who),
            ORG_MANAGER,
            operation,
            actor(actor_id),
            at(5),
            None,
        )
        .await
}

/// The Lab Mac session's `create_issue` call, pending its approval.
async fn raise_create_issue(world: &World) -> Pending {
    pending(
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
    )
}

/// SR1: authorize, then replay. Alice's approve commits and its answer is
/// lost; before she retries she is demoted to a Workspace Member (no
/// `ApproveToolCalls`) or removed from W. The retry under the same
/// `operationId` is refused and never hands her the committed card. Quinn,
/// no longer an Org Manager, likewise gets no replayed connector.
#[tokio::test]
async fn a_retry_after_lost_standing_is_refused_not_replayed() {
    for standing_loss in [
        "UPDATE workspace_members SET role='workspace_member' WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'",
        "UPDATE workspace_members SET state='removed',removed_at='2026-12-10T10:00:01.000Z',removed_by_person_id='019f0000-0000-7000-8000-00000000b0b0' WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'",
    ] {
        let world = org_world().await;
        let call = raise_create_issue(&world).await;
        let decide = || McpPersonOp::DecideMcpToolApproval {
            operation_id: RETRIED.parse().unwrap(),
            approval_id: call.approval.clone(),
            decision: McpToolApprovalDecision::Approve,
        };
        world.store.lose_next_answer_after_commit();
        assert_eq!(
            write(&world, ALICE, ALICE_ACTOR, decide()).await,
            Err(StoreFailure::AnswerLost)
        );
        world.store.seed(standing_loss).await;
        assert_eq!(
            write(&world, ALICE, ALICE_ACTOR, decide()).await.unwrap(),
            McpPersonReply::Refused {
                reason: McpPersonRefusal::NotPermitted
            },
            "{standing_loss}"
        );
        assert_eq!(
            world
                .store
                .count("SELECT count(*) FROM durable_action_approvals WHERE state='approved'")
                .await,
            1,
            "the first decision committed once and stays"
        );
    }
    let world = World::new().await;
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        write(&world, QUINN, QUINN_ACTOR, register(RETRIED, "Linear")).await,
        Err(StoreFailure::AnswerLost)
    );
    let demoted = CatalogAuthority {
        manages_organization: false,
    };
    assert_eq!(
        world
            .plane()
            .execute_person_write(
                &person(QUINN),
                demoted,
                register(RETRIED, "Linear"),
                actor(QUINN_ACTOR),
                at(6),
                None
            )
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
}

/// SR2: one grant per attachment and subject keeps its id. Quinn grants the
/// Triage Bot `ask`, then narrows it to `deny`: the first answer, the
/// update's answer, the readback and the update's replay all name one grant,
/// and the stored ceiling is the update's.
#[tokio::test]
async fn a_grant_update_keeps_its_grant_id_through_readback_and_replay() {
    let world = org_world().await;
    let attachment: McpAttachmentId = world
        .store
        .text("SELECT attachment_id FROM workspace_mcp_attachments")
        .await
        .parse()
        .unwrap();
    let grant = |operation: &str, ceiling| McpPersonOp::SetSubjectGrant {
        operation_id: operation.parse().unwrap(),
        attachment_id: attachment.clone(),
        subject_kind: GrantSubjectKind::WorkspaceBot,
        subject_id: BOT.into(),
        ceiling,
        state: GrantState::Active,
    };
    let created = write(
        &world,
        QUINN,
        QUINN_ACTOR,
        grant(OPERATION, GrantCeilingMode::Ask),
    )
    .await
    .unwrap();
    let McpPersonReply::SubjectGrant { grant: first } = created else {
        panic!("{created:?}")
    };
    let updated = write(
        &world,
        QUINN,
        QUINN_ACTOR,
        grant(RETRIED, GrantCeilingMode::Deny),
    )
    .await
    .unwrap();
    let McpPersonReply::SubjectGrant { grant: second } = &updated else {
        panic!("{updated:?}")
    };
    assert_eq!(second.grant_id, first.grant_id);
    assert_eq!(second.ceiling, GrantCeilingMode::Deny);
    let read = world
        .plane()
        .execute_person_op(
            &person(QUINN),
            ORG_MANAGER,
            McpPersonOp::ReadWorkspaceMcp {
                workspace_id: workspace(W),
            },
            at(6),
        )
        .await
        .unwrap();
    let McpPersonReply::WorkspaceMcp { attachments } = read else {
        panic!("{read:?}")
    };
    assert_eq!(attachments[0].grants, vec![second.clone()]);
    assert_eq!(
        write(
            &world,
            QUINN,
            QUINN_ACTOR,
            grant(RETRIED, GrantCeilingMode::Deny)
        )
        .await
        .unwrap(),
        updated
    );
    assert_eq!(
        world
            .store
            .text("SELECT grant_id||' '||ceiling_mode FROM workspace_mcp_subject_grants")
            .await,
        format!("{} deny", first.grant_id)
    );
}

/// H1 / DA-R7: Quinn registers a connector and the answer is lost after the
/// commit. The retry with the same `operationId` replays the identical
/// connector, and exactly one row exists. The same id with another intent, or
/// from another actor, is `OperationConflict` and writes nothing.
#[tokio::test]
async fn a_retried_person_write_replays_its_committed_answer() {
    let world = World::new().await;
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        write(&world, QUINN, QUINN_ACTOR, register(RETRIED, "Linear")).await,
        Err(StoreFailure::AnswerLost)
    );
    let McpPersonReply::Connector { connector } =
        write(&world, QUINN, QUINN_ACTOR, register(RETRIED, "Linear"))
            .await
            .unwrap()
    else {
        panic!("the retry did not replay a connector")
    };
    let stored: String = world
        .store
        .text("SELECT connector_id FROM mcp_connector_catalog")
        .await;
    assert_eq!(connector.connector_id.to_string(), stored);
    let again = write(&world, QUINN, QUINN_ACTOR, register(RETRIED, "Linear"))
        .await
        .unwrap();
    assert_eq!(again, McpPersonReply::Connector { connector });
    for (who, actor_id, display_name) in [
        (QUINN, QUINN_ACTOR, "Linear 2"),
        (ALICE, ALICE_ACTOR, "Linear"),
    ] {
        assert_eq!(
            write(&world, who, actor_id, register(RETRIED, display_name))
                .await
                .unwrap(),
            McpPersonReply::Refused {
                reason: McpPersonRefusal::OperationConflict
            },
            "{display_name}"
        );
    }
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_connector_catalog")
            .await,
        1
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM runtime_request_log")
            .await,
        1
    );
}

/// H1 on the one-tap decision: Alice's approve commits but its answer is
/// lost; her retry replays the same approved card rather than a refusal, and
/// the approval was decided once.
#[tokio::test]
async fn a_retried_decision_replays_the_card_it_committed() {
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
    let decide = || McpPersonOp::DecideMcpToolApproval {
        operation_id: RETRIED.parse().unwrap(),
        approval_id: call.approval.clone(),
        decision: McpToolApprovalDecision::Approve,
    };
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        write(&world, ALICE, ALICE_ACTOR, decide()).await,
        Err(StoreFailure::AnswerLost)
    );
    let replayed = write(&world, ALICE, ALICE_ACTOR, decide()).await.unwrap();
    assert!(
        matches!(&replayed, McpPersonReply::Approval { approval } if approval.approval_id == call.approval),
        "{replayed:?}"
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operation_audit_log WHERE outcome='approved'")
            .await,
        1
    );
}

/// A Workspace Member (no `ApproveToolCalls`) neither sees nor decides an
/// org approval; an operator still can.
#[tokio::test]
async fn a_member_without_approve_tool_calls_cannot_decide_an_org_approval() {
    let world = org_world().await;
    world.store.seed("
INSERT INTO signin_person_authorization_floors(id,organization_id,person_id,minimum_revision,state,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000f04','019f0000-0000-7000-8000-000000000001','019f0000-0000-7000-8000-0000000ca7a0',7,'active',0,0);
INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000e05','019f0000-0000-7000-8000-00000000000a','019f0000-0000-7000-8000-0000000ca7a0','workspace_member','active',1,'invite','019f0000-0000-7000-8000-00000000b0b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
").await;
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
    let plane = world.plane();
    let McpPersonReply::Approvals { approvals, .. } = plane
        .list_tool_approvals(
            &person(CARA),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            at(2),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(approvals.is_empty());
    for decision in [
        McpToolApprovalDecision::Approve,
        McpToolApprovalDecision::Decline,
    ] {
        assert_eq!(
            plane
                .decide_tool_approval(&person(CARA), &call.approval, decision, at(2))
                .await
                .unwrap(),
            McpPersonReply::Refused {
                reason: McpPersonRefusal::NotPermitted
            }
        );
    }
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM durable_action_approvals WHERE state='pending'")
            .await,
        1
    );
    assert!(matches!(
        plane
            .decide_tool_approval(
                &person(ALICE),
                &call.approval,
                McpToolApprovalDecision::Approve,
                at(3)
            )
            .await
            .unwrap(),
        McpPersonReply::Approval { .. }
    ));
}

#[tokio::test]
async fn the_wire_operations_keep_a_personal_approval_to_its_owner() {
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
    let run = |who: &str, operation: McpPersonOp| {
        let plane = world.plane();
        let who = person(who);
        async move {
            plane
                .execute_person_op(&who, ORG_MANAGER, operation, at(11))
                .await
                .unwrap()
        }
    };
    let list = || McpPersonOp::ListMcpToolApprovals {
        workspace_id: None,
        filter: ApprovalListFilter::Waiting,
        cursor: None,
        limit: 50,
    };
    let decide = || McpPersonOp::DecideMcpToolApproval {
        operation_id: OPERATION.parse().unwrap(),
        approval_id: approval.clone(),
        decision: McpToolApprovalDecision::Approve,
    };
    let McpPersonReply::Approvals { approvals, .. } = run(QUINN, list()).await else {
        panic!()
    };
    assert!(approvals.is_empty(), "Manager Q lists nothing of Alice's");
    assert_eq!(
        run(
            QUINN,
            McpPersonOp::ReadMcpToolApproval {
                approval_id: approval.clone()
            }
        )
        .await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    assert_eq!(
        run(QUINN, decide()).await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    let McpPersonReply::Approvals { approvals, .. } = run(ALICE, list()).await else {
        panic!()
    };
    assert_eq!(approvals.len(), 1);
    assert!(matches!(
        run(ALICE, decide()).await,
        McpPersonReply::Approval { .. }
    ));
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM durable_action_approvals WHERE state='approved'")
            .await,
        1
    );
}
