//! Raw plans and VM counts on the migrated database, outside the seed transaction.
use super::{
    approval_atomicity_person::person_attachment,
    approval_lease_upgrade::{LiveRun, allow_run, person_command},
    approval_store_cases::fixture_with_owner,
    fixtures::{key, operation_id, provider},
    native_approval_store::{FIXTURE_WORKSPACE, NativeApprovalStoreFixture, StoredSessionFacts},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

async fn measure(history: i64, live: bool) -> BTreeMap<&'static str, u64> {
    let (fixture, scope, requester) = fixture_with_owner().await;
    allow_run(&fixture).await;
    let pool = fixture.reopen_pool().await;
    let mut conn = pool.acquire().await.unwrap();
    let mut work = BTreeMap::new();
    let org = scope.organization_id.as_str();
    let machine = scope.run.enrollment.machine_id.as_str();
    let enrollment = scope.run.enrollment.enrollment_id.as_str();
    let run = scope.run.router_run.as_str();
    let session = requester.session_id.as_str();
    let workspace = FIXTURE_WORKSPACE;
    let member = "019ac19f-aa00-7000-8000-00000000000b";
    let timestamp = "1970-01-01T00:00:00.000Z";
    let lease = "019ac19f-aa00-7000-9000-000000000003";
    let activation = "019ac19f-aa00-7000-9000-000000000004";
    let expired = "019ac19f-aa00-7000-8000-000000000001";
    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
        INSERT INTO approval_grant_leases(approval_grant_lease_id,organization_id,workspace_id,issuer_person_id,
        issuer_org_revision,issuer_person_revision,issuer_membership_generation,issuer_workspace_auth_epoch,target_kind,duration_preset,duration_ms,
        granted_at_ms,hard_expires_at_ms,state,ended_at_ms,ended_reason,erase_after_ms,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-8000-%012x',i),?,?,?,1,1,1,1,'workspace_root','1h',3600000,0,3600000,
        'expired',3600000,'hard_expiry',608400000,?,? FROM seq")
        .bind(history).bind(org).bind(workspace).bind(member).bind(timestamp).bind(timestamp).execute(&mut *conn).await.unwrap();
    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
        INSERT INTO approval_grant_lease_activations(activation_id,approval_grant_lease_id,organization_id,machine_id,
        enrollment_id,router_run_id,activation_state,ended_at_ms,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-a000-%012x',i),?,?,?,?,printf('019ac19f-aa00-7000-b000-%012x',i),
        'retired',1,?,? FROM seq").bind(history).bind(expired).bind(org).bind(machine).bind(enrollment)
        .bind(timestamp).bind(timestamp).execute(&mut *conn).await.unwrap();

    macro_rules! probe {
        ($case:literal, $file:literal, $expected:expr, $($arg:expr),+) => {{
            let plan=sqlx::query_as::<_,(i64,i64,i64,String)>(concat!("EXPLAIN QUERY PLAN ",include_str!(concat!("../../../src/queries/approval_lease_",$file,".sql"))))
                $(.bind($arg))+.fetch_all(&mut *conn).await.unwrap();
            let ticks=Arc::new(AtomicU64::new(0));
            let observed=ticks.clone();
            conn.lock_handle().await.unwrap().set_progress_handler(1,move||{
                observed.fetch_add(1,Ordering::Relaxed);
                true
            });
            let rows=sqlx::query(include_str!(concat!("../../../src/queries/approval_lease_",$file,".sql")))
                $(.bind($arg))+.fetch_all(&mut *conn).await.unwrap();
            conn.lock_handle().await.unwrap().remove_progress_handler();
            assert_eq!(rows.len(),$expected,"{}",$case);
            let count=ticks.load(Ordering::Relaxed);
            println!("history={history} {} steps={count} {plan:?}",$case);
            assert!(work.insert($case,count).is_none());
        }};
    }
    let allowed = serde_json::to_string(&[workspace]).unwrap();
    probe!("eligible", "eligible_session", 1, session, workspace);
    probe!("missing", "eligible_session", 0, lease, workspace);
    probe!(
        "grant",
        "insert_grant",
        0,
        lease,
        org,
        workspace,
        member,
        1,
        1,
        1,
        1,
        "top_session",
        session,
        "1h",
        3600000,
        0,
        3600000,
        timestamp,
        timestamp
    );
    probe!(
        "live",
        "live_targets",
        1,
        org,
        workspace,
        "top_session",
        session
    );
    probe!(
        "live_miss",
        "live_targets",
        0,
        org,
        workspace,
        "top_session",
        lease
    );
    probe!(
        "root_miss",
        "live_targets",
        0,
        org,
        workspace,
        "workspace_root",
        None::<&str>
    );
    probe!("due", "overdue_grants", 1, org, 3600000);
    probe!("session", "session_grants", 1, org, session);
    probe!("recover", "recover_grants", 1, org, 0, machine, enrollment);
    let batch = serde_json::to_string(&[(activation, lease, run, machine, enrollment)]).unwrap();
    probe!("stage", "stage_activation", 0, &batch, org, timestamp);
    probe!("pending", "pending_activation", 1, &batch, org);
    probe!(
        "retry",
        "retry_activation",
        1,
        lease,
        run,
        org,
        machine,
        enrollment,
        0
    );
    probe!("run", "run_grants", 1, org, run);
    probe!("arm", "arm_activation", 0, 1, timestamp, lease, run);
    probe!("activate", "activate_grant", 0, timestamp, lease, 1);
    probe!(
        "activation",
        "activation_state",
        1,
        lease,
        run,
        org,
        machine,
        enrollment
    );
    probe!(
        "match",
        "matching_grants",
        1,
        org,
        workspace,
        session,
        run,
        machine,
        enrollment,
        1
    );
    probe!("get", "read_grant", 1, lease, org);
    probe!(
        "retry_armed",
        "retry_activation",
        0,
        lease,
        run,
        org,
        machine,
        enrollment,
        1
    );
    probe!("miss", "read_grant", 0, activation, org);
    probe!("old", "read_grant", 1, expired, org);
    probe!(
        "active_page",
        "list_page",
        1,
        org,
        &allowed,
        workspace,
        "",
        false,
        1,
        11
    );
    probe!(
        "first_page",
        "list_page",
        11,
        org,
        &allowed,
        None::<&str>,
        "",
        true,
        1,
        11
    );
    probe!(
        "cursor",
        "list_page",
        11,
        org,
        &allowed,
        workspace,
        expired,
        true,
        1,
        11
    );
    if live {
        let other = "019ac19f-aa00-7000-8000-00000000f901";
        sqlx::query(
            "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at)
            VALUES (?, 'Unrelated', 'active', ?, ?)",
        )
        .bind(other)
        .bind(timestamp)
        .bind(timestamp)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
            INSERT INTO approval_grant_leases(approval_grant_lease_id,organization_id,workspace_id,issuer_person_id,
            issuer_org_revision,issuer_person_revision,issuer_membership_generation,issuer_workspace_auth_epoch,
            target_kind,target_session_id,duration_preset,duration_ms,granted_at_ms,hard_expires_at_ms,state,created_at,updated_at)
            SELECT printf('019ac19f-aa00-7000-9300-%012x',i),?,CASE WHEN i%2=0 THEN ? ELSE ? END,?,
            1,1,1,1,'top_session',printf('019ac19f-aa00-7000-9400-%012x',i),'1h',3600000,0,3600000,'active',?,? FROM seq")
            .bind(history).bind(org).bind(other).bind(workspace).bind(member).bind(timestamp).bind(timestamp)
            .execute(&mut *conn).await.unwrap();
        let result=sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
            INSERT INTO approval_grant_lease_activations(activation_id,approval_grant_lease_id,organization_id,
            machine_id,enrollment_id,router_run_id,activation_state,armed_at_ms,created_at,updated_at)
            SELECT printf('019ac19f-aa00-7000-9500-%012x',i),printf('019ac19f-aa00-7000-9300-%012x',i),
            ?,?,?,?,'armed',1,?,? FROM seq")
            .bind(history).bind(org).bind(machine).bind(enrollment).bind(run).bind(timestamp).bind(timestamp)
            .execute(&mut *conn).await.unwrap();
        assert_eq!(result.rows_affected(), u64::try_from(history).unwrap());
        probe!(
            "live_match_hit",
            "matching_grants",
            1,
            org,
            workspace,
            session,
            run,
            machine,
            enrollment,
            1
        );
        probe!(
            "live_match_miss",
            "matching_grants",
            0,
            org,
            workspace,
            activation,
            run,
            machine,
            enrollment,
            1
        );
        probe!("live_session_hit", "session_grants", 1, org, session);
        probe!("live_session_miss", "session_grants", 0, org, activation);
        probe!(
            "live_recover",
            "recover_grants",
            1,
            org,
            1,
            machine,
            enrollment
        );
        drop(conn);
        pool.close().await;
        return work;
    }
    probe!("live_arms", "live_activations", 1, lease);
    probe!("retired_arms", "live_activations", 0, expired);
    probe!("retire", "retire_activations", 0, 2, timestamp, org, run);
    probe!(
        "end",
        "end_grant",
        0,
        "expired",
        2,
        "router_run_retired",
        604800002,
        timestamp,
        lease
    );
    probe!(
        "clear",
        "end_activations",
        0,
        "cleared",
        2,
        timestamp,
        expired
    );
    probe!("batch", "erase_activation_batch", 0, expired);
    probe!("remain", "remaining_activation", 1, expired);
    probe!("erase", "erase_activation_batch", 0, lease);
    probe!("delete", "erase_grant", 0, lease, 604800002);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM approval_grant_lease_activations")
            .fetch_one(&mut *conn)
            .await
            .unwrap(),
        history - 64
    );
    drop(conn);
    pool.close().await;
    measure_calls(fixture, LiveRun(scope), requester, history, &mut work).await;
    work
}

async fn measure_calls(
    mut fixture: NativeApprovalStoreFixture,
    run: LiveRun,
    requester: fleet_approvals::ApprovalSession,
    history: i64,
    work: &mut BTreeMap<&'static str, u64>,
) {
    use approval_request_protocol::{
        ActivateApprovalLeaseAckReply, ApprovalLeaseDurationPreset, ApprovalLeaseTarget,
        GrantApprovalLeaseReply, GrantApprovalLeaseRequest, ListApprovalLeasesReply,
        RevokeApprovalLeaseReply, RevokeApprovalLeaseRequest,
    };
    use fleet_approvals::{ApprovalApplyingStore, ApprovalHolderAdmission, LeaseAnswer};
    use fleet_signin::approval_person_commands::{
        ApprovalLeaseListRequest, ApprovalLeaseOperation as Op,
    };

    let web = person_attachment(&fixture, &run.0).await;
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let steps = Arc::new(AtomicU64::new(0));
    // Each command opens and closes its own pool, including the transaction boundaries.
    fixture.vm_steps = Some(steps.clone());
    let mut record = |case: &'static str| {
        let count = steps.swap(0, Ordering::Relaxed);
        println!("history={history} {case} steps={count} complete native call");
        assert!(work.insert(case, count).is_none());
    };
    for (case, start) in [("call_first", 1_u64), ("call_cursor", 11)] {
        let id = |n: u64| format!("019ac19f-aa00-7000-8000-{n:012x}");
        let list = Op::List(ApprovalLeaseListRequest {
            workspace_id: Some(FIXTURE_WORKSPACE.parse().unwrap()),
            include_ended: true,
            cursor: (start > 1).then(|| id(start - 1).parse().unwrap()),
            limit: 10_u16.try_into().unwrap(),
        });
        let LeaseAnswer::List(ListApprovalLeasesReply::Page { items, next }) =
            person_command(&fixture, &run, &web, list).await
        else {
            panic!("missing lease page")
        };
        assert_eq!(
            items
                .iter()
                .map(|item| item.approval_grant_lease_id.to_string())
                .collect::<Vec<_>>(),
            (start..start + 10).map(id).collect::<Vec<_>>()
        );
        assert_eq!(next.unwrap().as_str(), id(start + 9));
        record(case);
    }
    let grant = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::WorkspaceRoot {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        },
        duration_preset: ApprovalLeaseDurationPreset::OneHour,
        operation_id: operation_id(611),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant.clone()).await
    else {
        panic!("grant refused")
    };
    record("call_grant");
    assert!(matches!(
        person_command(&fixture, &run, &web, grant).await,
        LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted {lease: replay}) if replay == lease
    ));
    record("call_replay");
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    record("call_ack");
    let request = provider(&key(&run.0.run, 613), &requester, "Measured approval");
    let (raised, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store.raise_from_holder(&holder, Box::new(request)).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, effects) = raised.unwrap();
    assert_eq!(effects.release(&proof).unwrap().endings.len(), 1);
    record("call_raise");
    let revoke = Op::Revoke(RevokeApprovalLeaseRequest {
        approval_grant_lease_id: lease.approval_grant_lease_id,
        operation_id: operation_id(612),
    });
    assert!(matches!(
        person_command(&fixture, &run, &web, revoke).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { .. })
    ));
    record("call_revoke");
}

#[tokio::test]
async fn lease_queries_seek_past_unrelated_history() {
    compare_costs(false).await;
}

#[tokio::test]
async fn unrelated_live_passes_on_the_same_run_do_not_increase_work() {
    compare_costs(true).await;
}

#[tokio::test]
async fn recovery_seeks_the_active_session_past_ended_sessions_on_the_same_enrollment() {
    let small = recovery_steps_with_ended_sessions(100).await;
    let large = recovery_steps_with_ended_sessions(5000).await;
    assert!(
        small > 0 && large > 0 && large < 2 * small,
        "recover: {small} -> {large}"
    );
}

async fn recovery_steps_with_ended_sessions(ended: i64) -> u64 {
    use sqlx::Row;
    let (fixture, scope, requester) = fixture_with_owner().await;
    let run = LiveRun(scope);
    allow_run(&fixture).await;
    let web = person_attachment(&fixture, &run.0).await;
    let pass =
        super::approval_lease_upgrade::grant_session_pass(&fixture, &run, &web, &requester, 926)
            .await;
    let pool = fixture.reopen_pool().await;
    let mut conn = pool.acquire().await.unwrap();
    let machine = run.0.run.enrollment.machine_id.as_str();
    let enrollment = run.0.run.enrollment.enrollment_id.as_str();
    let timestamp = "1970-01-01T00:00:00.000Z";
    sqlx::query(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?1)
        INSERT INTO actor_identities(actor_id, actor_kind, created_at, updated_at)
        SELECT printf('019ac19f-aa00-7000-9600-%012x',i), 'session', ?2, ?2 FROM seq",
    )
    .bind(ended)
    .bind(timestamp)
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?1),
        ids(id) AS (SELECT printf('019ac19f-aa00-7000-9600-%012x',i) FROM seq)
        INSERT INTO actor_machine_sessions(central_session_id, launch_machine_id, launch_enrollment_id,
            launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id,
            attachment_generation, workspace_id, agent_program, session_kind, creator_kind,
            secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at,
            created_at, updated_at)
        SELECT id, ?2, ?3, id, ?2, ?3, id, 1, ?4, 'codex', 'ordinary', 'operator',
            'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA', 'confirmed', 'ended', ?5, 'ended_for_good', ?5, ?5, ?5 FROM ids")
        .bind(ended).bind(machine).bind(enrollment).bind(FIXTURE_WORKSPACE).bind(timestamp)
        .execute(&mut *conn).await.unwrap();
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT sum(session_state='active'), sum(session_state='ended') FROM actor_machine_sessions
         WHERE current_machine_id=? AND current_enrollment_id=? AND workspace_id=?",
    )
    .bind(machine)
    .bind(enrollment)
    .bind(FIXTURE_WORKSPACE)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(counts, (1, ended));

    let org = run.0.organization_id.as_str();
    let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("../../../src/queries/approval_lease_recover_grants.sql")
    ))
    .bind(org)
    .bind(0_i64)
    .bind(machine)
    .bind(enrollment)
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    let steps = Arc::new(AtomicU64::new(0));
    let observed = steps.clone();
    conn.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            observed.fetch_add(1, Ordering::Relaxed);
            true
        });
    let rows = sqlx::query(include_str!(
        "../../../src/queries/approval_lease_recover_grants.sql"
    ))
    .bind(org)
    .bind(0_i64)
    .bind(machine)
    .bind(enrollment)
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    conn.lock_handle().await.unwrap().remove_progress_handler();
    let count = steps.load(Ordering::Relaxed);
    println!("ended_sessions={ended} recover steps={count} {plan:?}");
    let [row] = rows.as_slice() else {
        panic!("expected exactly one recovered session grant")
    };
    assert_eq!(
        row.get::<String, _>("approval_grant_lease_id"),
        pass.as_str()
    );
    drop(conn);
    pool.close().await;
    count
}

async fn compare_costs(live: bool) {
    let small = measure(100, live).await;
    let large = measure(5000, live).await;
    for (key, count) in small {
        let later = large[key];
        assert!(
            count > 0 && later > 0 && later < 2 * count,
            "{key}: {count} -> {later}"
        );
    }
}

#[tokio::test]
async fn large_live_sets_neither_refuse_a_new_target_nor_truncate_recovery_and_revocation() {
    use approval_request_protocol::{
        ActivateApprovalLeaseAckReply, ApprovalLeaseDurationPreset, ApprovalLeaseTarget,
        GrantApprovalLeaseReply, GrantApprovalLeaseRequest, RevokeApprovalLeaseReply,
        RevokeApprovalLeaseRequest,
    };
    use fleet_approvals::{ApprovalApplyingStore, ApprovalHolderAdmission, LeaseAnswer};
    use fleet_signin::approval_person_commands::ApprovalLeaseOperation as Op;

    let (fixture, scope, _) = fixture_with_owner().await;
    let run = LiveRun(scope);
    allow_run(&fixture).await;
    let web = person_attachment(&fixture, &run.0).await;
    let pool = fixture.reopen_pool().await;
    let org = run.0.organization_id.as_str();
    let enrollment = &run.0.run.enrollment;
    let holder_run = run.0.run.router_run.as_str();
    let timestamp = "1970-01-01T00:00:00.000Z";
    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<300)
        INSERT INTO approval_grant_leases(approval_grant_lease_id,organization_id,workspace_id,issuer_person_id,
        issuer_org_revision,issuer_person_revision,issuer_membership_generation,issuer_workspace_auth_epoch,target_kind,target_session_id,
        duration_preset,duration_ms,granted_at_ms,hard_expires_at_ms,state,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-8100-%012x',i),?,?,'019ac19f-aa00-7000-8000-00000000000b',
        1,1,1,1,'top_session',printf('019ac19f-aa00-7000-8200-%012x',i),'1h',3600000,0,3600000,
        'pending_activation',?,? FROM seq")
        .bind(org).bind(FIXTURE_WORKSPACE).bind(timestamp).bind(timestamp).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
        SELECT target_session_id,'session',?1,?1 FROM approval_grant_leases",
    )
    .bind(timestamp)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id,
        launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,
        attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,
        session_state,registered_at,created_at,updated_at)
        SELECT target_session_id,?1,?2,target_session_id,?1,?2,target_session_id,1,workspace_id,'codex','ordinary','operator',
        'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?3,?3,?3 FROM approval_grant_leases")
        .bind(enrollment.machine_id.as_str()).bind(enrollment.enrollment_id.as_str()).bind(timestamp)
        .execute(&pool).await.unwrap();
    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<40)
        INSERT INTO approval_grant_lease_activations(activation_id,approval_grant_lease_id,organization_id,
        machine_id,enrollment_id,router_run_id,activation_state,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-8300-%012x',i),printf('019ac19f-aa00-7000-8100-%012x',i),
        ?,?,?,?,'pending_arm',?,? FROM seq")
        .bind(org).bind(enrollment.machine_id.as_str()).bind(enrollment.enrollment_id.as_str())
        .bind(holder_run).bind(timestamp).bind(timestamp).execute(&pool).await.unwrap();

    let grant = |number| {
        Op::Grant(GrantApprovalLeaseRequest {
            target: ApprovalLeaseTarget::WorkspaceRoot {
                workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            },
            duration_preset: ApprovalLeaseDurationPreset::OneHour,
            operation_id: operation_id(number),
        })
    };
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant(710)).await
    else {
        panic!("new target refused")
    };
    let id = lease.approval_grant_lease_id;
    assert!(
        matches!(person_command(&fixture, &run, &web, grant(711)).await,
        LeaseAnswer::Grant(GrantApprovalLeaseReply::ActiveLeaseExists { existing_lease_id }) if existing_lease_id == id)
    );
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store.acknowledge_lease(&holder, id.clone()).await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );

    sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<40)
        INSERT INTO approval_grant_lease_activations(activation_id,approval_grant_lease_id,organization_id,
        machine_id,enrollment_id,router_run_id,activation_state,armed_at_ms,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-8400-%012x',i),?,?,?,?,printf('019ac19f-aa00-7000-8500-%012x',i),
        'armed',0,?,? FROM seq")
        .bind(id.as_str()).bind(org).bind(enrollment.machine_id.as_str()).bind(enrollment.enrollment_id.as_str())
        .bind(timestamp).bind(timestamp).execute(&pool).await.unwrap();

    use sqlx::Row;
    let retiring = sqlx::query(include_str!(
        "../../../src/queries/approval_lease_run_grants.sql"
    ))
    .bind(org)
    .bind(holder_run)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(retiring.len(), 41);
    assert_eq!(
        retiring
            .iter()
            .filter(|row| row.get::<String, _>("target_kind") == "top_session")
            .count(),
        40
    );
    assert!(
        retiring
            .iter()
            .any(|row| row.get::<String, _>("approval_grant_lease_id") == id.as_str())
    );
    assert_eq!(
        sqlx::query(include_str!(
            "../../../src/queries/approval_lease_recover_grants.sql"
        ))
        .bind(org)
        .bind(0_i64)
        .bind(enrollment.machine_id.as_str())
        .bind(enrollment.enrollment_id.as_str())
        .fetch_all(&pool)
        .await
        .unwrap()
        .len(),
        301
    );
    assert_eq!(
        sqlx::query(include_str!(
            "../../../src/queries/approval_lease_overdue_grants.sql"
        ))
        .bind(org)
        .bind(3600000_i64)
        .fetch_all(&pool)
        .await
        .unwrap()
        .len(),
        301
    );
    assert_eq!(
        sqlx::query(include_str!(
            "../../../src/queries/approval_lease_live_activations.sql"
        ))
        .bind(id.as_str())
        .fetch_all(&pool)
        .await
        .unwrap()
        .len(),
        41
    );
    let (recovered, evidence) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store.offer_run_leases(&holder).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, pending) = recovered.unwrap();
    assert_eq!(pending.release(&proof).unwrap().leases.len(), 300);
    assert_eq!(
        evidence
            .sql_writes
            .iter()
            .filter(|(sql, _)| *sql
                == include_str!("../../../src/queries/approval_lease_stage_activation.sql"))
            .count(),
        3
    );
    assert_eq!(
        evidence
            .sql_reads
            .iter()
            .filter(|sql| **sql
                == include_str!("../../../src/queries/approval_lease_pending_activation.sql"))
            .count(),
        3
    );
    let revoke = Op::Revoke(RevokeApprovalLeaseRequest {
        approval_grant_lease_id: id.clone(),
        operation_id: operation_id(712),
    });
    assert!(matches!(
        person_command(&fixture, &run, &web, revoke).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { .. })
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM approval_grant_lease_activations
        WHERE approval_grant_lease_id=? AND activation_state='cleared'"
        )
        .bind(id.as_str())
        .fetch_one(&pool)
        .await
        .unwrap(),
        41
    );
    pool.close().await;
}
