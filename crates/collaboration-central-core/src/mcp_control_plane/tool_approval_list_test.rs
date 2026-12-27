//! Proofs for `listMcpToolApprovals` (T-0140 section D2, `DESIGN-REVIEW-3.md`):
//! - `waiting` with 1,000 decided rows uses `durable_action_approvals_by_workspace`
//!   before and after `ANALYZE`, with and without cursor/workspace, and reads
//!   zero decided rows (verified by query plan and VM-step parity).
//! - `waiting` excludes pending rows whose `expires_at` has passed even before
//!   the expiry sweep runs; `all` still includes them.
//! - Newest-first ordering, every visible card once across every page size with
//!   interleaved and long hidden runs, `next` always a card the caller got and
//!   `null` on an exact-fit final page, and stability when deciding a card
//!   between pages.
use super::MCP_APPROVAL_PENDING_TTL_MS;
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

/// Number of historical decided rows seeded to prove `waiting` ignores them.
const DECIDED_BACKLOG_ROWS: usize = 1_000;
/// Number of consecutive hidden rows in one middle gap to prove the scan never
/// ends early and empty with a `next`.
const LONG_HIDDEN_RUN: usize = 25;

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

async fn seed_decided_approvals(world: &World, count: usize) {
    let attachment_id = world
        .store
        .text("SELECT attachment_id FROM workspace_mcp_attachments WHERE workspace_id='019f0000-0000-7000-8000-00000000000a' LIMIT 1")
        .await;
    let account_id = world
        .store
        .text("SELECT account_id FROM mcp_connected_accounts LIMIT 1")
        .await;
    let mut sql = String::from("BEGIN;");
    for index in 0..count {
        let op_id = format!("01900000-0000-7000-8000-{:012x}", index + 1);
        let approval_id = format!("01900000-0000-7000-8001-{:012x}", index + 1);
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
            "INSERT INTO mcp_tool_approval_details(approval_id,operation_id,workspace_id,caller_kind,caller_person_id,source_session_id,source_machine_id,source_router_run_id,source_bot_id,attachment_id,account_id,account_generation,tool_name,intent_digest,required_approver_person_id,admission_revisions_json,consume_deadline_ms,consumed_at,armed_lease_id,created_at,updated_at) VALUES ('{approval_id}','{op_id}','{W}','person_oauth','{ALICE}',NULL,NULL,NULL,NULL,'{attachment_id}','{account_id}',1,'create_issue','{digest}',NULL,'{{\"workspacePolicyRevision\":1,\"attachmentRevision\":1,\"catalogRevision\":1,\"accountGeneration\":1,\"membershipGeneration\":1,\"attachmentGeneration\":null}}',NULL,NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:01.000Z');"
        )
        .unwrap();
    }
    sql.push_str("COMMIT;");
    world.store.seed(&sql).await;
}

async fn assert_waiting_plans(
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
        let stmt = list_tool_approvals_statement(
            workspace_opt,
            ApprovalListFilter::Waiting,
            cursor_opt,
            50,
            now,
        )
        .unwrap();
        let plan = world.store.query_plan(stmt).await;
        let joined = plan.join(" | ");
        assert!(
            joined.contains("durable_action_approvals_by_workspace"),
            "{phase} ({workspace_opt:?}, {cursor_opt:?}): expected workspace index seek, got {joined}"
        );
        assert!(
            !joined.contains("sqlite_autoindex_durable_action_approvals_1"),
            "{phase} ({workspace_opt:?}, {cursor_opt:?}): regressed to PK scan through decided rows: {joined}"
        );
        if workspace_opt.is_some() {
            assert!(
                !joined.contains("USE TEMP B-TREE FOR ORDER BY"),
                "{phase} single-workspace waiting should not sort in temp B-tree: {joined}"
            );
        }
    }
    // `all` without workspace uses PK order with no temp B-tree.
    let all_stmt =
        list_tool_approvals_statement(None, ApprovalListFilter::All, Some(cursor), 50, now)
            .unwrap();
    let all_plan = world.store.query_plan(all_stmt).await.join(" | ");
    assert!(
        !all_plan.contains("USE TEMP B-TREE FOR ORDER BY"),
        "{phase} all-without-workspace should avoid temp B-tree: {all_plan}"
    );
}

#[tokio::test]
async fn waiting_with_a_thousand_decided_rows_uses_the_index_and_reads_only_waiting() {
    let world = org_world().await;
    let ws = workspace(W);
    let mut waiting_ids = Vec::new();
    for index in 0..5_usize {
        let offset = 10 + i64::try_from(index).unwrap();
        waiting_ids.push(raise_call(&world, "linear__create_issue", index, offset).await);
    }
    waiting_ids.reverse(); // newest first
    let cursor = waiting_ids[1].clone();
    let now = at(100);

    assert_waiting_plans(&world, &ws, &cursor, now, "before-backlog").await;
    let (baseline_steps, baseline_reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            now,
        ))
        .await;
    let McpPersonReply::Approvals {
        approvals: baseline_cards,
        next: baseline_next,
    } = baseline_reply.unwrap()
    else {
        panic!("expected approvals");
    };
    let got_baseline: Vec<_> = baseline_cards
        .iter()
        .map(|c| c.approval_id.clone())
        .collect();
    assert_eq!(got_baseline, waiting_ids);
    assert_eq!(baseline_next, None);

    seed_decided_approvals(&world, DECIDED_BACKLOG_ROWS).await;
    assert_waiting_plans(&world, &ws, &cursor, now, "1000-decided-pre-analyze").await;
    world.store.seed("ANALYZE").await;
    assert_waiting_plans(&world, &ws, &cursor, now, "1000-decided-post-analyze").await;

    let (with_backlog_steps, backlog_reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            now,
        ))
        .await;
    let McpPersonReply::Approvals {
        approvals: backlog_cards,
        next: backlog_next,
    } = backlog_reply.unwrap()
    else {
        panic!("expected approvals");
    };
    let got_backlog: Vec<_> = backlog_cards
        .iter()
        .map(|c| c.approval_id.clone())
        .collect();
    assert_eq!(got_backlog, waiting_ids);
    assert_eq!(backlog_next, None);
    assert!(
        with_backlog_steps < baseline_steps * 2,
        "waiting scanned decided rows: baseline={baseline_steps}, with_1000_decided={with_backlog_steps}"
    );

    // Cursor page after ANALYZE also reads only the remaining waiting rows.
    let (cursor_steps, cursor_reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            Some(&cursor),
            50,
            now,
        ))
        .await;
    let McpPersonReply::Approvals {
        approvals: cursor_cards,
        next: cursor_next,
    } = cursor_reply.unwrap()
    else {
        panic!("expected approvals");
    };
    let got_cursor: Vec<_> = cursor_cards.iter().map(|c| c.approval_id.clone()).collect();
    assert_eq!(got_cursor, waiting_ids[2..]);
    assert_eq!(cursor_next, None);
    assert!(
        cursor_steps < baseline_steps * 2,
        "cursor waiting scanned decided rows: baseline={baseline_steps}, cursor={cursor_steps}"
    );

    // 1,000 decided + 0 waiting after ANALYZE still uses index and returns empty.
    for id in &waiting_ids {
        let _ = approve(&world, id, ALICE, 200).await;
    }
    world.store.seed("ANALYZE").await;
    assert_waiting_plans(&world, &ws, &cursor, at(250), "1000-decided-0-waiting").await;
    let (empty_steps, empty_reply) = world
        .store
        .vm_steps(world.plane().list_tool_approvals(
            &person(ALICE),
            None,
            ApprovalListFilter::Waiting,
            None,
            50,
            at(250),
        ))
        .await;
    assert_eq!(
        empty_reply.unwrap(),
        McpPersonReply::Approvals {
            approvals: Vec::new(),
            next: None,
        }
    );
    assert!(
        empty_steps < baseline_steps,
        "0-waiting with 1,000 decided rows scanned too much: empty={empty_steps}, baseline={baseline_steps}"
    );
}

#[tokio::test]
async fn waiting_excludes_pending_rows_whose_expires_at_has_passed() {
    let world = org_world().await;
    let first = raise_call(&world, "linear__create_issue", 1, 0).await;
    let second = raise_call(&world, "linear__create_issue", 2, 5_000).await;
    let list = |filter, now_ms| {
        let plane = world.plane();
        async move {
            let McpPersonReply::Approvals { approvals, next } = plane
                .list_tool_approvals(&person(ALICE), None, filter, None, 50, at(now_ms))
                .await
                .unwrap()
            else {
                panic!("expected approvals");
            };
            assert_eq!(next, None);
            approvals
                .into_iter()
                .map(|c| c.approval_id)
                .collect::<Vec<_>>()
        }
    };

    // 1ms before first expires: both waiting.
    assert_eq!(
        list(ApprovalListFilter::Waiting, MCP_APPROVAL_PENDING_TTL_MS - 1).await,
        vec![second.clone(), first.clone()]
    );
    // Exactly at first's expires_at (no sweep has run; DB state is still 'pending'):
    // first is gone from waiting, still in all.
    assert_eq!(
        list(ApprovalListFilter::Waiting, MCP_APPROVAL_PENDING_TTL_MS).await,
        vec![second.clone()]
    );
    assert_eq!(
        list(ApprovalListFilter::All, MCP_APPROVAL_PENDING_TTL_MS).await,
        vec![second.clone(), first.clone()]
    );
    // Past second's expires_at: waiting is empty, all still has both newest first.
    assert_eq!(
        list(
            ApprovalListFilter::Waiting,
            MCP_APPROVAL_PENDING_TTL_MS + 5_000
        )
        .await,
        Vec::<McpToolApprovalId>::new()
    );
    assert_eq!(
        list(ApprovalListFilter::All, MCP_APPROVAL_PENDING_TTL_MS + 5_000).await,
        vec![second, first]
    );
}

#[tokio::test]
async fn paging_is_newest_first_with_hidden_runs_exact_fit_null_next_and_mid_page_decisions() {
    let world = org_world().await;
    // Add Alice's personal attachment in W (hidden from Manager Quinn under F-35).
    let connector = world.org_connector().await;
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
    let personal_attachment = {
        let reply = world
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
            .unwrap();
        let McpPersonReply::Attachment { attachment } = reply else {
            panic!("{reply:?}");
        };
        let bound = world
            .plane()
            .bind_personal_account(
                &person(ALICE),
                &attachment.attachment_id,
                &alice_account,
                at(0),
            )
            .await
            .unwrap();
        assert!(matches!(bound, McpPersonReply::Attachment { .. }));
        attachment.attachment_id
    };
    let reviewed = world
        .review(
            &personal_attachment,
            ALICE,
            &[("create_issue", ToolRuleSetting::Inherit {})],
        )
        .await;
    assert!(matches!(reviewed, McpPersonReply::Proposal { .. }));

    // Also attach org connector in W2 (hidden from Quinn, visible only to Bob).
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
    let w2_reviewed = world
        .review(
            &w2_attachment,
            BOB,
            &[("create_issue", ToolRuleSetting::Inherit {})],
        )
        .await;
    assert!(matches!(w2_reviewed, McpPersonReply::Proposal { .. }));

    // Interleave visible (linear__create_issue) and hidden (alice_mail__create_issue)
    // approvals: trailing hidden (oldest), visible, long run of 25 hidden, visible,
    // leading hidden (newest).
    let mut seq = 0_usize;
    let mut visible_asc = Vec::new();
    let mut hidden_ids = std::collections::BTreeSet::new();
    async fn push_hidden(world: &World, seq: &mut usize, n: usize) -> Vec<McpToolApprovalId> {
        let start = *seq;
        *seq += n;
        let mut ids = Vec::new();
        for i in start..start + n {
            let offset = 10 + i64::try_from(i).unwrap();
            ids.push(raise_call(world, "alice_mail__create_issue", i, offset).await);
        }
        ids
    }
    // Also raise a hidden approval in W2 (other workspace).
    let w2_hidden = pending(
        &world
            .plane()
            .evaluate_and_start(
                &world.person_caller(BOB, W2),
                "w2_linear__create_issue",
                json!({"w2": true}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    )
    .approval;
    hidden_ids.insert(w2_hidden);
    // 3 trailing hidden (oldest, sit after the last visible card in DESC order).
    for id in push_hidden(&world, &mut seq, 3).await {
        hidden_ids.insert(id);
    }
    for visible_index in 0..7 {
        seq += 1;
        let offset = 10 + i64::try_from(seq).unwrap();
        visible_asc.push(raise_call(&world, "linear__create_issue", seq, offset).await);
        let gap = if visible_index == 3 {
            LONG_HIDDEN_RUN
        } else {
            2
        };
        for id in push_hidden(&world, &mut seq, gap).await {
            hidden_ids.insert(id);
        }
    }
    // 2 leading hidden (newest).
    for id in push_hidden(&world, &mut seq, 2).await {
        hidden_ids.insert(id);
    }
    let expected_desc: Vec<_> = visible_asc.iter().rev().cloned().collect();
    let now = at(5_000);

    // Every page size 1..=10, for both `waiting` and `all`:
    for filter in [ApprovalListFilter::Waiting, ApprovalListFilter::All] {
        for page_size in 1_u16..=10 {
            let mut cursor = None;
            let mut seen = Vec::new();
            loop {
                let McpPersonReply::Approvals { approvals, next } = world
                    .plane()
                    .list_tool_approvals(
                        &person(QUINN),
                        None,
                        filter,
                        cursor.as_ref(),
                        page_size,
                        now,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected approvals");
                };
                assert!(approvals.len() <= usize::from(page_size));
                if let Some(ref next_id) = next {
                    assert_eq!(
                        approvals.len(),
                        usize::from(page_size),
                        "filter={filter:?} limit={page_size}: non-null next on short/empty page"
                    );
                    assert_eq!(
                        Some(next_id),
                        approvals.last().map(|card| &card.approval_id),
                        "filter={filter:?} limit={page_size}: next must be the last visible card"
                    );
                    assert!(!hidden_ids.contains(next_id));
                }
                for card in &approvals {
                    assert!(!hidden_ids.contains(&card.approval_id));
                    seen.push(card.approval_id.clone());
                }
                match next {
                    Some(next_id) => cursor = Some(next_id),
                    None => break,
                }
            }
            assert_eq!(
                seen, expected_desc,
                "filter={filter:?} limit={page_size}: mismatch"
            );
        }
    }

    // Exact-fit single page (limit = 7 with 7 visible and 3 trailing hidden) has `next: None`.
    let McpPersonReply::Approvals {
        approvals: exact_fit,
        next: exact_next,
    } = world
        .plane()
        .list_tool_approvals(
            &person(QUINN),
            None,
            ApprovalListFilter::Waiting,
            None,
            7,
            now,
        )
        .await
        .unwrap()
    else {
        panic!("expected approvals");
    };
    assert_eq!(exact_fit.len(), 7);
    assert_eq!(exact_next, None);

    // Deciding an earlier card AND the cursor card itself between page 1 and page 2
    // of `waiting` neither drops nor duplicates any remaining older card.
    let McpPersonReply::Approvals {
        approvals: page1,
        next: page1_next,
    } = world
        .plane()
        .list_tool_approvals(
            &person(QUINN),
            None,
            ApprovalListFilter::Waiting,
            None,
            3,
            now,
        )
        .await
        .unwrap()
    else {
        panic!("expected page 1");
    };
    let page1_ids: Vec<_> = page1.iter().map(|c| c.approval_id.clone()).collect();
    assert_eq!(page1_ids, expected_desc[0..3]);
    let cursor_id = page1_next.expect("page 1 next");
    assert_eq!(cursor_id, expected_desc[2]);
    let _ = approve(&world, &expected_desc[0], QUINN, 5_001).await;
    let _ = approve(&world, &cursor_id, QUINN, 5_002).await;

    let mut remaining = Vec::new();
    let mut cur = Some(cursor_id);
    while let Some(c) = cur {
        let McpPersonReply::Approvals { approvals, next } = world
            .plane()
            .list_tool_approvals(
                &person(QUINN),
                None,
                ApprovalListFilter::Waiting,
                Some(&c),
                3,
                at(5_010),
            )
            .await
            .unwrap()
        else {
            panic!("expected page");
        };
        remaining.extend(approvals.into_iter().map(|card| card.approval_id));
        cur = next;
    }
    assert_eq!(remaining, expected_desc[3..]);
}
