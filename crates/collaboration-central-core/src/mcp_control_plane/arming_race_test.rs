//! R4 at the arming boundary on real SQLite, with the test store's
//! interleaving seam: a poll is held after its admission reads and before its
//! transaction begins while a competing writer commits. Competing pollers
//! arm once; the SQL liveness fence and every admission revision refuse a
//! change that lands in that window, independently of the poll's pre-read.
use super::VerifiedMcpCaller;
use super::call_fixtures::{Pending, approve, org_world, pending};
use super::test_fixtures::{ALICE, MANAGER, QUINN, W, World, at, person, tool};
use central_link_protocol::mcp_control_plane_rpc::{
    McpPersonReply, McpPortalRefusal, McpPortalReply,
};
use serde_json::json;
use workspace_model::mcp_control_plane::{McpAuditOutcome, McpToolDescriptors};

/// Poll once; while that poll is held after its admission reads and before
/// its transaction, run `competitor`.
async fn poll_interleaved(
    world: &World,
    call: &Pending,
    competitor: impl Future<Output = ()>,
) -> McpPortalReply {
    let plane = world.plane();
    world
        .store
        .interleaved(
            plane.poll_decision(&call.operation, &call.token, at(21)),
            competitor,
        )
        .await
        .unwrap()
}

async fn armed_count(world: &World) -> i64 {
    world
        .store
        .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
        .await
}

/// An approved `create_issue` call by `caller`, approved by `approver`.
async fn approved_call(world: &World, caller: &VerifiedMcpCaller, approver: &str) -> Pending {
    let call = pending(
        &world
            .plane()
            .evaluate_and_start(
                caller,
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    );
    let decided = approve(world, &call.approval, approver, 20).await;
    assert!(
        matches!(decided, McpPersonReply::Approval { .. }),
        "{decided:?}"
    );
    call
}

/// Two pollers truly interleave: B arms and commits after A's admission
/// reads and before A's commit. A arms nothing and is told `AlreadyConsumed`.
#[tokio::test]
async fn a_poller_that_loses_the_commit_race_is_already_consumed() {
    let world = org_world().await;
    let call = approved_call(&world, &world.session_caller(), ALICE).await;
    let competitor = async {
        let reply = world
            .plane()
            .poll_decision(&call.operation, &call.token, at(21))
            .await
            .unwrap();
        assert!(matches!(reply, McpPortalReply::Armed { .. }), "{reply:?}");
    };
    assert_eq!(
        Box::pin(poll_interleaved(&world, &call, competitor)).await,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::AlreadyConsumed
        }
    );
    assert_eq!(armed_count(&world).await, 1);
    assert_eq!(
        super::operation_rows::read_audit_outcomes(&world.store, &call.operation)
            .await
            .unwrap(),
        [
            McpAuditOutcome::Pending,
            McpAuditOutcome::Approved,
            McpAuditOutcome::Armed
        ]
    );
}

/// Who is calling: the admission tuple's membership generation is the
/// machine allowance's for a session and the membership's for a person.
#[derive(Clone, Copy, Debug)]
enum CallerKind {
    Session,
    SessionWithRun,
    AlicePerson,
}

/// One change to what the poll admitted.
#[derive(Clone, Copy, Debug)]
enum AdmissionChange {
    /// Raw fixture SQL the store commits on its own.
    Sql(&'static str),
    /// The upstream changes `create_issue`'s schema through the real catalog
    /// update: a new per-tool schema revision no review covers yet.
    ToolSchema,
}

/// When the change lands relative to the poll.
#[derive(Clone, Copy, Debug)]
enum Moment {
    /// Before the poll reads: its pre-read refuses.
    BeforeThePoll,
    /// After the poll's reads, before its commit: only SQL can refuse.
    AfterItsReads,
}

async fn change_admission(world: &World, change: AdmissionChange) {
    match change {
        AdmissionChange::Sql(sql) => world.store.seed(sql).await,
        AdmissionChange::ToolSchema => {
            let connector = world
                .store
                .text("SELECT connector_id FROM mcp_connector_catalog")
                .await
                .parse()
                .unwrap();
            let mut changed = tool("create_issue", 1);
            changed.input_schema = json!({"type": "object", "required": ["title"]});
            let updated = world
                .plane()
                .update_connector_tools(
                    &person(QUINN),
                    MANAGER,
                    &connector,
                    1,
                    McpToolDescriptors::try_from(vec![changed, tool("list", 1)]).unwrap(),
                    at(21),
                )
                .await
                .unwrap();
            assert!(
                matches!(updated, McpPersonReply::Connector { .. }),
                "{updated:?}"
            );
        }
    }
}

async fn caller_for(world: &World, kind: CallerKind) -> (VerifiedMcpCaller, &'static str) {
    match kind {
        CallerKind::Session => (world.session_caller(), ALICE),
        CallerKind::AlicePerson => (world.person_caller(ALICE, W), QUINN),
        CallerKind::SessionWithRun => {
            let mut caller = world.session_caller();
            world.store.seed("INSERT INTO approval_router_runs(router_run_id,organization_id,machine_id,enrollment_id,registration_order,registered_at,retired_at,created_at,updated_at)
                SELECT '019f0000-0000-7000-8000-00000000cafe',id,current_machine_id,current_enrollment_id,1,
                registered_at,NULL,registered_at,registered_at FROM actor_machine_sessions CROSS JOIN signin_authorization_floors").await;
            let super::McpCallerIdentity::MachineSession { router_run_id, .. } =
                &mut caller.identity
            else {
                panic!("expected session")
            };
            *router_run_id = Some("019f0000-0000-7000-8000-00000000cafe".parse().unwrap());
            (caller, ALICE)
        }
    }
}

/// The liveness fence and all admission revision
/// fields, each moved before the poll and, separately, inside the window
/// between the poll's reads and its commit: refused `StaleAdmission`, and
/// nothing armed or consumed.
fn admission_changes() -> [(&'static str, CallerKind, AdmissionChange); 15] {
    use AdmissionChange::{Sql, ToolSchema};
    use CallerKind::{AlicePerson, Session, SessionWithRun};
    [
        (
            "portable reattachment",
            Session,
            Sql("UPDATE actor_machine_sessions SET attachment_generation=attachment_generation+1"),
        ),
        (
            "router run retired",
            SessionWithRun,
            Sql("UPDATE approval_router_runs SET retired_at='2026-12-10T10:00:15.000Z'"),
        ),
        (
            "run belongs to a different organization",
            SessionWithRun,
            Sql(
                "UPDATE approval_router_runs SET organization_id='019f0000-0000-7000-8000-000000000002'",
            ),
        ),
        (
            "run belongs to another machine",
            SessionWithRun,
            Sql(
                "UPDATE approval_router_runs SET machine_id='019f0000-0000-7000-8000-00000000aac1'",
            ),
        ),
        (
            "run belongs to a different enrollment",
            SessionWithRun,
            Sql(
                "UPDATE approval_router_runs SET enrollment_id='019f0000-0000-7000-8000-00000000eeef'",
            ),
        ),
        (
            "enrollment ended",
            Session,
            Sql("UPDATE login_machine_approvals SET state='ended'"),
        ),
        (
            "session ended",
            Session,
            Sql("UPDATE actor_machine_sessions SET session_state='ended'"),
        ),
        (
            "allowance withdrawn",
            Session,
            Sql("UPDATE login_machine_allowances SET state='withdrawn'"),
        ),
        (
            "workspace_policy_revision",
            Session,
            Sql(
                "UPDATE workspace_mcp_attachments SET workspace_policy_revision=workspace_policy_revision+1",
            ),
        ),
        (
            "attachment_revision",
            Session,
            Sql("UPDATE workspace_mcp_attachments SET attachment_revision=attachment_revision+1"),
        ),
        (
            "catalog_revision",
            Session,
            Sql("UPDATE mcp_connector_catalog SET catalog_revision=catalog_revision+1"),
        ),
        (
            "account_generation",
            Session,
            Sql("UPDATE mcp_connected_accounts SET account_generation=account_generation+1"),
        ),
        (
            "membership_generation (machine allowance)",
            Session,
            Sql("UPDATE login_machine_allowances SET allowance_generation=allowance_generation+1"),
        ),
        (
            "membership_generation (person)",
            AlicePerson,
            Sql(
                "UPDATE workspace_members SET membership_generation=membership_generation+1 WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'",
            ),
        ),
        ("reviewed_tool_schema_revision", Session, ToolSchema),
    ]
}

#[tokio::test]
async fn the_liveness_fence_and_every_admission_revision_hold_in_sql() {
    for (name, caller_kind, change) in admission_changes() {
        for moment in [Moment::BeforeThePoll, Moment::AfterItsReads] {
            let world = org_world().await;
            let (caller, approver) = caller_for(&world, caller_kind).await;
            let call = approved_call(&world, &caller, approver).await;
            let reply = match moment {
                Moment::BeforeThePoll => {
                    change_admission(&world, change).await;
                    world
                        .plane()
                        .poll_decision(&call.operation, &call.token, at(21))
                        .await
                        .unwrap()
                }
                Moment::AfterItsReads => {
                    Box::pin(poll_interleaved(
                        &world,
                        &call,
                        change_admission(&world, change),
                    ))
                    .await
                }
            };
            assert_eq!(
                reply,
                McpPortalReply::Refused {
                    reason: McpPortalRefusal::StaleAdmission
                },
                "{name} {moment:?}"
            );
            assert_eq!(armed_count(&world).await, 0, "{name} {moment:?}");
            assert_eq!(
                world
                    .store
                    .count("SELECT count(*) FROM mcp_tool_approval_details WHERE consumed_at IS NOT NULL")
                    .await,
                0,
                "{name} {moment:?}"
            );
        }
    }
}

/// The control: with nothing moved in the window, the held poll arms. So a
/// refusal above is the change's, not the seam's.
#[tokio::test]
async fn a_held_poll_with_nothing_moved_arms() {
    for caller_kind in [
        CallerKind::Session,
        CallerKind::SessionWithRun,
        CallerKind::AlicePerson,
    ] {
        let world = org_world().await;
        let (caller, approver) = caller_for(&world, caller_kind).await;
        let call = approved_call(&world, &caller, approver).await;
        let reply = Box::pin(poll_interleaved(&world, &call, async {})).await;
        assert!(
            matches!(reply, McpPortalReply::Armed { .. }),
            "{caller_kind:?} {reply:?}"
        );
        assert_eq!(armed_count(&world).await, 1, "{caller_kind:?}");
    }
}

#[tokio::test]
async fn direct_allow_rechecks_admission_after_its_reads() {
    for (name, kind, change) in admission_changes() {
        let world = org_world().await;
        let (caller, _) = caller_for(&world, kind).await;
        let plane = world.plane();
        let call = plane.evaluate_and_start(&caller, "linear__list", json!({}), None, at(10));
        let started = Box::pin(
            world
                .store
                .interleaved(call, change_admission(&world, change)),
        )
        .await
        .unwrap();
        assert_eq!(
            started.reply,
            McpPortalReply::Refused {
                reason: McpPortalRefusal::StaleAdmission
            },
            "{name}"
        );
        assert_eq!(armed_count(&world).await, 0, "{name}");
    }
}

#[tokio::test]
async fn direct_allow_distinguishes_a_duplicate_from_stale_admission() {
    let world = org_world().await;
    let (caller, _) = caller_for(&world, CallerKind::SessionWithRun).await;
    let plane = world.plane();
    let start = || {
        plane.evaluate_and_start(
            &caller,
            "linear__list",
            json!({}),
            Some(super::call_fixtures::KEY.parse().unwrap()),
            at(10),
        )
    };
    let competing = async {
        assert!(matches!(
            start().await.unwrap().reply,
            McpPortalReply::Armed { .. }
        ));
    };
    let loser = Box::pin(world.store.interleaved(start(), competing))
        .await
        .unwrap();
    assert_eq!(
        loser.reply,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::OperationConflict
        }
    );
    assert_eq!(armed_count(&world).await, 1);
}

#[tokio::test]
async fn direct_allow_with_a_live_run_and_no_change_arms() {
    let world = org_world().await;
    let (caller, _) = caller_for(&world, CallerKind::SessionWithRun).await;
    let plane = world.plane();
    let start = plane.evaluate_and_start(&caller, "linear__list", json!({}), None, at(10));
    let control = Box::pin(world.store.interleaved(start, async {}))
        .await
        .unwrap();
    assert!(matches!(control.reply, McpPortalReply::Armed { .. }));
    assert_eq!(armed_count(&world).await, 1);
}

#[tokio::test]
async fn session_standing_and_commit_guards_seek_live_identity_indexes() {
    use super::caller_standing::{live_router_run, standing_sql};
    use super::tool_arming::session_guard;
    use sqlx::{Connection, Row, SqliteConnection};

    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for (phase, allowance, queries) in [
        (
            "standing",
            "a",
            [standing_sql!(""), standing_sql!(live_router_run!())],
        ),
        (
            "commit",
            "login_machine_allowances",
            [session_guard!(""), session_guard!(live_router_run!())],
        ),
    ] {
        for (with_run, sql) in [false, true].into_iter().zip(queries) {
            let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .fetch_all(&mut db)
                .await
                .unwrap();
            let steps = plan
                .iter()
                .map(|row| row.get::<&str, _>("detail"))
                .collect::<Vec<_>>();
            let details = steps.join(" | ");
            eprintln!("session {phase} with_run={with_run}: {details}");
            assert!(
                !steps.iter().any(|step| step.starts_with("SCAN ")),
                "{details}"
            );
            let allowance_seek = format!(
                "SEARCH {allowance} USING INDEX login_machine_allowances_machine_workspace \
                 (machine_id=? AND workspace_id=?)"
            );
            for seek in [
                allowance_seek.as_str(),
                "SEARCH s USING INDEX sqlite_autoindex_actor_machine_sessions_1 \
                 (central_session_id=?)",
                "SEARCH e USING INDEX sqlite_autoindex_login_machine_approvals_1 (approval_id=?)",
            ] {
                assert!(steps.contains(&seek), "missing {seek}: {details}");
            }
            // SQLite 3.51 names the lookup of an EXISTS condition "EXISTS".
            let run_seek = "SEARCH r EXISTS USING INDEX sqlite_autoindex_approval_router_runs_1 (router_run_id=?)";
            assert_eq!(steps.contains(&run_seek), with_run, "{details}");
            assert_eq!(
                details.contains("approval_router_runs"),
                with_run,
                "{details}"
            );
        }
    }
}
