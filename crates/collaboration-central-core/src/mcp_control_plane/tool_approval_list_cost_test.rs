//! Query-plan, VM-step cost, fixed-batch, and per-call permission-cache proofs
//! for `listMcpToolApprovals` (T-0140 section D2 + Change 2):
//! - All eight SQL statements use their intended index both before and after
//!   `ANALYZE`: `waiting` seeks `durable_action_approvals_by_workspace`, and
//!   `all` walks `sqlite_autoindex_durable_action_approvals_1` downwards with
//!   no temp B-tree sort (neither `by_requester` nor `by_workspace`).
//! - With 1,000 older decided rows that genuinely decode as real cards, a
//!   filling page of `all` and `waiting` (all 8 variants) costs about the same
//!   with 0 and with 1,000 older rows.
//! - Within one `list_tool_approvals` call, `may_decide` is remembered per
//!   `(workspace, audience)` pair (`AnyApprover`, `CallingPerson`,
//!   `OtherPerson`), never across calls, and fixed-size scan batches keep
//!   `limit = 1` from reading row by row.
use super::call_fixtures::{approve, org_world, pending};
use super::test_fixtures::{ALICE, BOB, QUINN, W, W2, World, at, person, workspace};
use super::tool_approval_list_queries::list_tool_approvals_statement;
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, ApprovalListFilter, AttachmentBindingRequest, McpPersonReply, ToolRuleSetting,
};
use serde_json::json;
use std::fmt::Write as _;
use workspace_ids::WorkspaceId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AttachmentLoadingMode, AttachmentSubjectPolicy, McpToolApprovalId, ToolRuleMode,
};
use workspace_model::workspace_membership::JoinRequestState;

/// Number of historical decided rows seeded to prove `waiting` and `all` stay
/// bounded by the batch size rather than history length.
const DECIDED_BACKLOG_ROWS: usize = 1_000;
/// Number of newer pending rows seeded so both the first page and a cursor
/// page at `limit = 50` fill within one fixed scan batch (101 rows).
const NEWER_PENDING_ROWS: usize = 105;

async fn raise_call(world: &World, tool: &str, tag: usize, now_ms: i64) -> McpToolApprovalId {
    pending(
        &world
            .plane()
            .evaluate_and_start(
                &world.session_caller(),
                tool,
                json!({"seq": tag}),
                None,
                at(now_ms),
            )
            .await
            .unwrap()
            .reply,
    )
    .approval
}

/// Seed `count` older declined rows in workspace `W` whose columns satisfy
/// every decoder invariant so `list_tool_approvals(..., All, ...)` really
/// decodes them as `McpToolApprovalCard`s.
async fn seed_readable_decided_approvals(world: &World, count: usize) -> Vec<McpToolApprovalId> {
    let attachment_id = world
        .store
        .text("SELECT attachment_id FROM workspace_mcp_attachments WHERE workspace_id='019f0000-0000-7000-8000-00000000000a' LIMIT 1")
        .await;
    let account_id = world
        .store
        .text("SELECT account_id FROM mcp_connected_accounts LIMIT 1")
        .await;
    let mut ids = Vec::with_capacity(count);
    let mut sql = String::from("BEGIN;");
    for index in 0..count {
        let op_id = format!("01900000-0000-7000-8000-{:012x}", index + 1);
        let approval_id = format!("01900000-0000-7000-8001-{:012x}", index + 1);
        ids.push(approval_id.parse().unwrap());
        let item = format!("hist-{index}");
        let digest = format!("{index:064x}");
        writeln!(
            sql,
            "INSERT INTO durable_action_approvals(approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at) VALUES ('{approval_id}','mcp_tool_call','{W}','{ALICE}',3,5,'declined','manager_declined','{ALICE}','2026-12-10T10:00:01.000Z','2026-12-10T11:00:00.000Z','{{\"operationId\":\"{op_id}\"}}','2026-12-10T10:00:00.000Z','2026-12-10T10:00:01.000Z');"
        )
        .unwrap();
        writeln!(
            sql,
            "INSERT INTO mcp_operations(operation_id,workspace_id,op_authority,op_principal,op_item,op_key_source,attachment_id,account_id,account_generation,tool_name,intent_digest,canonical_invocation_json,result_json,backend_kind,state_kind,revision,approval_id,dispatch_lease_id,armed_deadline_ms,poll_token_hash,ambiguous_reason,not_dispatched_reason,expires_at,created_at,updated_at) VALUES ('{op_id}','{W}','session','p','{item}','stock','{attachment_id}','{account_id}',1,'create_issue','{digest}','{{\"n\":{index}}}',NULL,'remote_mcp','not_dispatched',1,'{approval_id}',NULL,NULL,NULL,NULL,'declined','2026-12-10T11:00:00.000Z','2026-12-10T10:00:00.000Z','2026-12-10T10:00:01.000Z');"
        )
        .unwrap();
        writeln!(
            sql,
            "INSERT INTO mcp_tool_approval_details(approval_id,operation_id,workspace_id,caller_kind,caller_person_id,source_session_id,source_machine_id,source_router_run_id,source_bot_id,attachment_id,account_id,account_generation,tool_name,intent_digest,required_approver_person_id,admission_revisions_json,consume_deadline_ms,consumed_at,armed_lease_id,created_at,updated_at) VALUES ('{approval_id}','{op_id}','{W}','person_oauth','{ALICE}',NULL,NULL,NULL,NULL,'{attachment_id}','{account_id}',1,'create_issue','{digest}',NULL,'{{\"workspacePolicyRevision\":1,\"catalogRevision\":1,\"toolSchemaRevision\":1,\"attachmentRevision\":1,\"accountGeneration\":1,\"membershipGeneration\":1}}',NULL,NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:01.000Z');"
        )
        .unwrap();
    }
    sql.push_str("COMMIT;");
    world.store.seed(&sql).await;
    ids
}

async fn assert_all_eight_plans(
    world: &World,
    ws: &WorkspaceId,
    cursor: &McpToolApprovalId,
    now: Timestamp,
    phase: &str,
) {
    for (workspace_opt, cursor_opt) in [
        (None, None),
        (None, Some(cursor)),
        (Some(ws), None),
        (Some(ws), Some(cursor)),
    ] {
        let waiting_stmt = list_tool_approvals_statement(
            workspace_opt,
            ApprovalListFilter::Waiting,
            cursor_opt,
            101,
            now,
        )
        .unwrap();
        let waiting_plan = world.store.query_plan(waiting_stmt).await.join(" | ");
        assert!(
            waiting_plan.contains("durable_action_approvals_by_workspace"),
            "{phase} waiting ({workspace_opt:?}, {cursor_opt:?}): expected workspace index seek, got {waiting_plan}"
        );
        assert!(
            !waiting_plan.contains("sqlite_autoindex_durable_action_approvals_1"),
            "{phase} waiting ({workspace_opt:?}, {cursor_opt:?}): regressed to PK scan: {waiting_plan}"
        );
        assert!(
            !waiting_plan.contains("durable_action_approvals_by_requester"),
            "{phase} waiting ({workspace_opt:?}, {cursor_opt:?}): regressed to requester index: {waiting_plan}"
        );
        if workspace_opt.is_some() {
            assert!(
                !waiting_plan.contains("USE TEMP B-TREE FOR ORDER BY"),
                "{phase} single-workspace waiting should not sort: {waiting_plan}"
            );
        }

        let all_stmt = list_tool_approvals_statement(
            workspace_opt,
            ApprovalListFilter::All,
            cursor_opt,
            101,
            now,
        )
        .unwrap();
        let all_plan = world.store.query_plan(all_stmt).await.join(" | ");
        assert!(
            all_plan.contains("sqlite_autoindex_durable_action_approvals_1"),
            "{phase} all ({workspace_opt:?}, {cursor_opt:?}): expected primary-key walk, got {all_plan}"
        );
        assert!(
            !all_plan.contains("durable_action_approvals_by_requester"),
            "{phase} all ({workspace_opt:?}, {cursor_opt:?}): regressed to requester index: {all_plan}"
        );
        assert!(
            !all_plan.contains("durable_action_approvals_by_workspace"),
            "{phase} all ({workspace_opt:?}, {cursor_opt:?}): regressed to workspace index: {all_plan}"
        );
        assert!(
            !all_plan.contains("USE TEMP B-TREE FOR ORDER BY"),
            "{phase} all ({workspace_opt:?}, {cursor_opt:?}): should walk PK downwards without sorting: {all_plan}"
        );
    }
}

fn count_permission_reads(reads: &[&str]) -> usize {
    reads
        .iter()
        .filter(|sql| sql.contains("FROM workspace_members"))
        .count()
}

fn count_approval_batch_reads(reads: &[&str]) -> usize {
    reads
        .iter()
        .filter(|sql| {
            sql.contains("FROM durable_action_approvals")
                || sql.contains("CROSS JOIN durable_action_approvals")
        })
        .count()
}

#[tokio::test]
async fn all_eight_plans_and_filling_page_steps_stay_bounded_with_a_thousand_readable_decided_rows()
{
    let world = org_world().await;
    let ws = workspace(W);
    let mut waiting_ids = Vec::with_capacity(NEWER_PENDING_ROWS);
    for index in 0..NEWER_PENDING_ROWS {
        let offset = 10 + i64::try_from(index).unwrap();
        waiting_ids.push(raise_call(&world, "linear__create_issue", index, offset).await);
    }
    waiting_ids.reverse(); // newest first
    let cursor = waiting_ids[2].clone();
    let oldest_pending = waiting_ids.last().unwrap().clone();
    let now = at(1_000);

    assert_all_eight_plans(&world, &ws, &cursor, now, "before-backlog").await;

    let cases = [
        (ApprovalListFilter::Waiting, None, None),
        (ApprovalListFilter::Waiting, None, Some(&cursor)),
        (ApprovalListFilter::Waiting, Some(&ws), None),
        (ApprovalListFilter::Waiting, Some(&ws), Some(&cursor)),
        (ApprovalListFilter::All, None, None),
        (ApprovalListFilter::All, None, Some(&cursor)),
        (ApprovalListFilter::All, Some(&ws), None),
        (ApprovalListFilter::All, Some(&ws), Some(&cursor)),
    ];

    let mut baseline_steps = Vec::with_capacity(cases.len());
    for (filter, ws_opt, cursor_opt) in cases {
        let (steps, reply) = world
            .store
            .vm_steps(world.plane().list_tool_approvals(
                &person(ALICE),
                ws_opt,
                filter,
                cursor_opt,
                50,
                now,
            ))
            .await;
        let McpPersonReply::Approvals { approvals, next } = reply.unwrap() else {
            panic!("expected approvals");
        };
        let expected_start = if cursor_opt.is_some() { 3 } else { 0 };
        let got: Vec<_> = approvals.iter().map(|c| c.approval_id.clone()).collect();
        assert_eq!(got, waiting_ids[expected_start..expected_start + 50]);
        assert_eq!(next, Some(waiting_ids[expected_start + 49].clone()));
        baseline_steps.push(steps);
    }

    let decided_ids = seed_readable_decided_approvals(&world, DECIDED_BACKLOG_ROWS).await;
    assert_all_eight_plans(&world, &ws, &cursor, now, "1000-decided-pre-analyze").await;
    world.store.seed("ANALYZE").await;
    assert_all_eight_plans(&world, &ws, &cursor, now, "1000-decided-post-analyze").await;

    for (index, (filter, ws_opt, cursor_opt)) in cases.into_iter().enumerate() {
        let (steps, reply) = world
            .store
            .vm_steps(world.plane().list_tool_approvals(
                &person(ALICE),
                ws_opt,
                filter,
                cursor_opt,
                50,
                now,
            ))
            .await;
        let McpPersonReply::Approvals { approvals, next } = reply.unwrap() else {
            panic!("expected approvals");
        };
        let expected_start = if cursor_opt.is_some() { 3 } else { 0 };
        let got: Vec<_> = approvals.iter().map(|c| c.approval_id.clone()).collect();
        assert_eq!(got, waiting_ids[expected_start..expected_start + 50]);
        assert_eq!(next, Some(waiting_ids[expected_start + 49].clone()));
        let base = baseline_steps[index];
        assert!(
            steps * 2 < base * 3,
            "case {index} ({filter:?}, ws={}, cursor={}) grew with 1,000 older decided rows: base={base}, with_1000={steps}",
            ws_opt.is_some(),
            cursor_opt.is_some(),
        );
    }

    // Prove the 1,000 seeded decided rows genuinely decode as real cards and
    // paging into them costs about the same as any other filling page of `all`.
    let (decided_page_steps, decided_reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            Some(&ws),
            ApprovalListFilter::All,
            Some(&oldest_pending),
            50,
            now,
        ))
        .await;
    let McpPersonReply::Approvals {
        approvals: decided_cards,
        next: decided_next,
    } = decided_reply.unwrap()
    else {
        panic!("expected approvals");
    };
    let expected_decided_top: Vec<_> = decided_ids.iter().rev().take(50).cloned().collect();
    let got_decided_top: Vec<_> = decided_cards
        .iter()
        .map(|c| c.approval_id.clone())
        .collect();
    assert_eq!(got_decided_top, expected_decided_top);
    assert!(
        decided_cards
            .iter()
            .all(|c| c.state == JoinRequestState::Declined)
    );
    assert_eq!(decided_next, Some(expected_decided_top[49].clone()));
    let all_ws_cursor_base = baseline_steps[7];
    assert!(
        decided_page_steps * 2 < all_ws_cursor_base * 3,
        "decided page scanned too much: base={all_ws_cursor_base}, decided_page={decided_page_steps}"
    );
}

#[tokio::test]
async fn waiting_with_zero_pending_and_a_thousand_decided_rows_stays_cheap() {
    let world = org_world().await;
    let ws = workspace(W);
    let one = raise_call(&world, "linear__create_issue", 1, 10).await;
    let (baseline_steps, _) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            at(100),
        ))
        .await;
    let _ = approve(&world, &one, ALICE, 150).await;
    let _ = seed_readable_decided_approvals(&world, DECIDED_BACKLOG_ROWS).await;
    world.store.seed("ANALYZE").await;
    assert_all_eight_plans(&world, &ws, &one, at(200), "0-waiting-1000-decided").await;

    let (empty_steps, reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            at(200),
        ))
        .await;
    assert_eq!(
        reply.unwrap(),
        McpPersonReply::Approvals {
            approvals: Vec::new(),
            next: None,
        }
    );
    assert!(
        empty_steps < baseline_steps * 2,
        "0-waiting with 1,000 decided rows scanned too much: baseline={baseline_steps}, empty={empty_steps}"
    );
}

fn approval_ids(reply: McpPersonReply) -> (Vec<McpToolApprovalId>, Option<McpToolApprovalId>) {
    let McpPersonReply::Approvals { approvals, next } = reply else {
        panic!("expected approvals, got {reply:?}");
    };
    let ids = approvals.into_iter().map(|c| c.approval_id).collect();
    (ids, next)
}

#[tokio::test]
async fn per_call_permission_cache_and_fixed_batch_size_cover_hidden_workspaces_and_personal_cards()
{
    let world = org_world().await;
    let connector = world.org_connector().await;
    let w2_account = world
        .connect_as(&connector, AccountOwnership::OrgShared {}, QUINN, "w2-org")
        .await;
    let w2_attachment = world
        .attach_org_in(
            W2,
            BOB,
            &connector,
            &w2_account,
            "w2_linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    assert!(matches!(
        world
            .review(
                &w2_attachment,
                BOB,
                &[("create_issue", ToolRuleSetting::Inherit {})]
            )
            .await,
        McpPersonReply::Proposal { .. }
    ));

    let alice_account = world
        .connect_as(
            &connector,
            AccountOwnership::PersonalOwnerOnly {
                owner_person_id: person(ALICE),
            },
            ALICE,
            "alice-personal",
        )
        .await;
    let McpPersonReply::Attachment { attachment } = world
        .plane()
        .attach_connector(
            &person(QUINN),
            super::AttachRequest {
                workspace: workspace(W),
                connector: connector.clone(),
                binding: AttachmentBindingRequest::PersonalOwnerOnly {
                    owner_person_id: person(ALICE),
                },
                alias: "alice_mail".try_into().unwrap(),
                ceiling: ToolRuleMode::Allow,
                subject_policy: AttachmentSubjectPolicy::AllMembersAndMachines,
                loading_mode: AttachmentLoadingMode::Direct,
            },
            at(0),
        )
        .await
        .unwrap()
    else {
        panic!("expected personal attachment");
    };
    assert!(matches!(
        world
            .plane()
            .bind_personal_account(
                &person(ALICE),
                &attachment.attachment_id,
                &alice_account,
                at(0)
            )
            .await
            .unwrap(),
        McpPersonReply::Attachment { .. }
    ));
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

    // Seed 2 older org cards in W2 (visible to Bob), then 30 newer org cards +
    // 5 interleaved personal Alice cards in W (all hidden from Bob).
    let mut w2_ids = Vec::new();
    for i in 0..2_usize {
        let id = pending(
            &world
                .plane()
                .evaluate_and_start(
                    &world.person_caller(BOB, W2),
                    "w2_linear__create_issue",
                    json!({"w2": i}),
                    None,
                    at(10 + i64::try_from(i).unwrap()),
                )
                .await
                .unwrap()
                .reply,
        )
        .approval;
        w2_ids.push(id);
    }
    let mut w_org_ids = Vec::new();
    let mut w_personal_ids = Vec::new();
    for i in 0..30_usize {
        let offset = 100 + i64::try_from(i).unwrap();
        w_org_ids.push(raise_call(&world, "linear__create_issue", i, offset).await);
        if i < 5 {
            w_personal_ids
                .push(raise_call(&world, "alice_mail__create_issue", 100 + i, offset).await);
        }
    }
    let now = at(5_000);

    // 1. Many hidden rows in one workspace at `limit = 1`: ONE permission read
    //    (for W AnyApprover; OtherPerson needs zero) and ONE fixed-size batch.
    let (reads_w_hidden, reply_w_hidden) = world
        .store
        .record_reads(world.plane().list_tool_approvals(
            &person(BOB),
            Some(&workspace(W)),
            ApprovalListFilter::All,
            None,
            1,
            now,
        ))
        .await;
    assert_eq!(approval_ids(reply_w_hidden.unwrap()), (Vec::new(), None));
    assert_eq!(count_permission_reads(&reads_w_hidden), 1);
    assert_eq!(count_approval_batch_reads(&reads_w_hidden), 1);

    // 2. Two workspaces, one with the right (W2) and one without (W), at
    //    `limit = 1`: ONE batch read and TWO permission reads (one per ws).
    let (reads_two_ws, reply_two_ws) = world
        .store
        .record_reads(world.plane().list_tool_approvals(
            &person(BOB),
            None,
            ApprovalListFilter::All,
            None,
            1,
            now,
        ))
        .await;
    let expected_w2_newest = w2_ids.last().unwrap().clone();
    assert_eq!(
        approval_ids(reply_two_ws.unwrap()),
        (vec![expected_w2_newest.clone()], Some(expected_w2_newest))
    );
    assert_eq!(count_permission_reads(&reads_two_ws), 2);
    assert_eq!(count_approval_batch_reads(&reads_two_ws), 1);

    // 3. Personal owner's card next to a manager's in W: demote Alice to
    //    `workspace_member` (ViewWorkspace, no ApproveToolCalls). Alice sees
    //    all 5 personal cards and 0 manager cards with 2 permission reads;
    //    Manager Quinn sees all 30 manager cards and 0 personal cards with 1.
    world
        .store
        .seed(&format!(
            "UPDATE workspace_members SET role='workspace_member' WHERE workspace_id='{W}' AND person_id='{ALICE}'"
        ))
        .await;
    let (reads_alice, reply_alice) = world
        .store
        .record_reads(world.plane().list_tool_approvals(
            &person(ALICE),
            Some(&workspace(W)),
            ApprovalListFilter::All,
            None,
            50,
            now,
        ))
        .await;
    let expected_personal_desc: Vec<_> = w_personal_ids.iter().rev().cloned().collect();
    assert_eq!(
        approval_ids(reply_alice.unwrap()),
        (expected_personal_desc, None)
    );
    assert_eq!(count_permission_reads(&reads_alice), 2);

    let (reads_quinn, reply_quinn) = world
        .store
        .record_reads(world.plane().list_tool_approvals(
            &person(QUINN),
            Some(&workspace(W)),
            ApprovalListFilter::All,
            None,
            50,
            now,
        ))
        .await;
    let expected_org_desc: Vec<_> = w_org_ids.iter().rev().cloned().collect();
    assert_eq!(
        approval_ids(reply_quinn.unwrap()),
        (expected_org_desc, None)
    );
    assert_eq!(count_permission_reads(&reads_quinn), 1);

    // 4. Nothing is remembered between calls: removing Quinn from W takes
    //    effect on the next call with a fresh permission read.
    world
        .store
        .seed(&format!(
            "UPDATE workspace_members SET state='removed', removed_at='2026-12-10T10:00:05.000Z', removed_by_person_id='{QUINN}' WHERE workspace_id='{W}' AND person_id='{QUINN}'"
        ))
        .await;
    let (reads_after_remove, reply_after_remove) = world
        .store
        .record_reads(world.plane().list_tool_approvals(
            &person(QUINN),
            Some(&workspace(W)),
            ApprovalListFilter::All,
            None,
            50,
            now,
        ))
        .await;
    assert_eq!(
        approval_ids(reply_after_remove.unwrap()),
        (Vec::new(), None)
    );
    assert_eq!(count_permission_reads(&reads_after_remove), 1);
}
