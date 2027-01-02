use central_engine_test_support::{reach::ReachTracker, sqlite::key};
use central_storage::{ReadOutcome, SqlValue, StoreFailure};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use hegel::generators as gs;
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use workspace_model as m;

const DRAIN: &str = include_str!("workspace_sql/drain.sql");
const STAMP: &str = "2026-12-09T00:00:00Z";

async fn database() -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspace_areas VALUES (?1,'Area','D','open',?2,?2,1)")
        .bind(key(1))
        .bind(STAMP)
        .execute(&mut db)
        .await
        .unwrap();
    for thread in [10, 11] {
        sqlx::query("INSERT INTO workspace_threads(thread_id,area_id,title,creator,state,created_at,updated_at,created_position) VALUES (?1,?2,'Thread',?3,'open',?4,?4,?5)")
            .bind(key(thread)).bind(key(1)).bind(key(2)).bind(STAMP).bind(i64::from(thread)).execute(&mut db).await.unwrap();
    }
    db
}

async fn drain(
    db: &mut SqliteConnection,
    through: i64,
    limit: i64,
) -> Result<WorkspaceRows, StoreFailure> {
    let rows = sqlx::query(DRAIN)
        .bind(through)
        .bind(limit)
        .fetch_all(db)
        .await
        .unwrap();
    WorkspaceRows::decode(ReadOutcome {
        columns: vec!["row_kind".into(), "payload".into()],
        rows: rows
            .iter()
            .map(|row| {
                vec![
                    SqlValue::Text(row.get("row_kind")),
                    SqlValue::Text(row.get("payload")),
                ]
            })
            .collect(),
    })
}

#[tokio::test]
async fn drain_seeks_base_tables_from_the_pending_page() {
    let mut db = database().await;
    let plan = sqlx::query(concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("workspace_sql/drain.sql")
    ))
    .fetch_all(&mut db)
    .await
    .unwrap();
    let steps: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    for step in &steps {
        if let Some(table) = step
            .strip_prefix("SCAN ")
            .and_then(|s| s.split_whitespace().next())
        {
            assert!(
                !table.starts_with("workspace_") && !matches!(table, "wp" | "t" | "m" | "r"),
                "{steps:?}"
            );
        }
    }
    for seek in [
        "changes_position (position>?)",
        "sqlite_autoindex_workspace_threads_1 (thread_id=?)",
        "thread_members_joined_by_thread_position (thread_id=?)",
        "sqlite_autoindex_workspace_posts_1 (post_id=?)",
        "project_roles_one_active (project_id=? AND role=?)",
        "deliverable_roles_one_active (deliverable_id=? AND role=?)",
    ] {
        assert!(
            steps
                .iter()
                .any(|step| step.starts_with("SEARCH ") && step.contains(seek)),
            "{seek}: {steps:?}"
        );
    }
}

async fn seed_post(db: &mut SqliteConnection, thread: u32, position: u32, addresses: &str) {
    sqlx::query("INSERT INTO workspace_posts VALUES (?1,?2,?3,'Body',?4,?5,?5,?6)")
        .bind(key(100 + position))
        .bind(key(thread))
        .bind(key(2))
        .bind(addresses)
        .bind(STAMP)
        .bind(i64::from(position))
        .execute(&mut *db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspace_changes VALUES (?1,?2,'posted','post',?3,?4,NULL,?5,NULL,NULL,?6,?6)")
        .bind(key(200+position)).bind(i64::from(position)).bind(key(100+position)).bind(key(thread)).bind(key(2)).bind(STAMP)
        .execute(db).await.unwrap();
}

async fn assert_corrupt_addresses(expected_column: &str, shapes: &[&str]) {
    let mut db = database().await;
    seed_post(&mut db, 10, 1, "[]").await;
    for shape in shapes {
        sqlx::query("UPDATE workspace_posts SET addressees=?")
            .bind(*shape)
            .execute(&mut db)
            .await
            .unwrap();
        let error = drain(&mut db, 0, 1).await.err();
        assert_eq!(error, Some(corrupt(expected_column)), "addressees {shape}");
    }
}

#[tokio::test]
async fn malformed_document_reaches_the_post_decoder() {
    assert_corrupt_addresses("workspace_posts.addressees", &["{"]).await;
}

#[tokio::test]
async fn string_elements_reach_the_post_decoder() {
    assert_corrupt_addresses("workspace_posts", &[r#"["abc"]"#, r#"["{"]"#]).await;
}

#[tokio::test]
async fn invalid_address_shapes_identify_the_post_record() {
    assert_corrupt_addresses(
        "workspace_posts",
        &[
            "{}",
            "[123]",
            "[null]",
            r#""x""#,
            r#"[{"kind":"projectRole","projectId":7,"role":"lead"}]"#,
            r#"[{"kind":"projectRole","projectId":"019a0000-0000-7000-8000-000000000005"}]"#,
        ],
    )
    .await;
}

async fn seed_assignments(db: &mut SqliteConnection, size: u32) {
    // Each project and deliverable has a current and a previous holder.
    // Only the first pair is addressed in the scaling workload.
    let mut seed = String::new();
    for n in 1..=size {
        let project = key(10000 + n);
        let deliverable = key(20000 + n);
        let current = key(30000 + n);
        let previous = key(40000 + n);
        let area = key(1);
        seed.push_str(&format!("
            INSERT INTO workspace_projects VALUES ('{project}','{area}','Project','D','open','{STAMP}','{STAMP}',{n});
            INSERT INTO workspace_deliverables(deliverable_id,project_id,title,created_at,updated_at,created_position) VALUES ('{deliverable}','{project}','Delivery','{STAMP}','{STAMP}',{n});
            INSERT INTO workspace_project_roles VALUES
                ('{}','{project}','lead','{previous}','{STAMP}','{STAMP}','{STAMP}','{STAMP}',{n}*3-2),
                ('{}','{project}','lead','{current}','{STAMP}',NULL,'{STAMP}','{STAMP}',{n}*3-1),
                ('{}','{project}','advisor','{previous}','{STAMP}',NULL,'{STAMP}','{STAMP}',{n}*3);
            INSERT INTO workspace_deliverable_roles VALUES
                ('{}','{deliverable}','implementer','{previous}','{STAMP}','{STAMP}','{STAMP}','{STAMP}',{n}*2-1),
                ('{}','{deliverable}','implementer','{current}','{STAMP}',NULL,'{STAMP}','{STAMP}',{n}*2);
            INSERT INTO workspace_thread_members VALUES
                ('{}','{}','{previous}','observer',1,'{STAMP}','{STAMP}','{STAMP}',{n});
        ",key(50000+n),key(60000+n),key(70000+n),key(80000+n),key(90000+n),key(100000+n),key(10)));
    }
    for thread in [10, 11] {
        seed.push_str(&format!(
            "INSERT INTO workspace_thread_members VALUES
            ('{}','{}','{}','participant',0,NULL,'{STAMP}','{STAMP}',{size}+{thread});",
            key(110000 + thread),
            key(thread),
            key(2)
        ));
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(db)
        .await
        .unwrap();
}

fn project_address(n: u32, role: m::ProjectRole) -> m::Addressee {
    m::Addressee::ProjectRole {
        project_id: key(10000 + n).parse().unwrap(),
        role,
    }
}

fn deliverable_address(n: u32, role: m::DeliverableRole) -> m::Addressee {
    m::Addressee::DeliverableRole {
        deliverable_id: key(20000 + n).parse().unwrap(),
        role,
    }
}

async fn addressed_workspace(size: u32) -> SqliteConnection {
    let mut db = database().await;
    seed_assignments(&mut db, size).await;
    let addresses = vec![
        project_address(1, m::ProjectRole::Lead),
        deliverable_address(1, m::DeliverableRole::Implementer),
    ];
    seed_post(&mut db, 10, 1, &m::encode_json(&addresses).unwrap()).await;
    db
}

#[tokio::test]
async fn drain_returns_only_joined_members_and_addressed_active_roles() {
    let mut db = addressed_workspace(2).await;
    let rows = drain(&mut db, 0, 1).await.unwrap();
    assert!(
        rows.members
            .iter()
            .all(|member| member.state == m::MembershipState::Joined)
    );
    assert!(
        rows.project_roles
            .iter()
            .all(|role| role.state == m::AssignmentState::Active)
    );
    assert!(
        rows.deliverable_roles
            .iter()
            .all(|role| role.state == m::AssignmentState::Active)
    );
    assert_eq!(rows.members.len(), 1);
    assert_eq!(rows.members[0].thread_id.as_str(), key(10));
    assert_eq!(rows.project_roles.len(), 1);
    assert_eq!(rows.project_roles[0].project_role_id.as_str(), key(60001));
    assert_eq!(rows.deliverable_roles.len(), 1);
    assert_eq!(
        rows.deliverable_roles[0].deliverable_role_id.as_str(),
        key(90001)
    );
}

async fn drain_work(size: u32) -> usize {
    let mut db = addressed_workspace(size).await;
    let instructions = Arc::new(AtomicUsize::new(0));
    let counter = instructions.clone();
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let rows = drain(&mut db, 0, 1).await.unwrap();
    db.lock_handle().await.unwrap().remove_progress_handler();
    assert_eq!(rows.posts.len(), 1);
    assert!(
        rows.project_roles
            .iter()
            .any(|r| r.project_role_id.as_str() == key(60001))
    );
    assert!(
        rows.deliverable_roles
            .iter()
            .any(|r| r.deliverable_role_id.as_str() == key(90001))
    );
    instructions.load(Ordering::Relaxed)
}

#[tokio::test]
async fn drain_work_is_independent_of_unrelated_roles_and_departed_members() {
    let short = drain_work(100).await;
    let long = drain_work(2000).await;
    eprintln!("drain instructions {short} -> {long}");
    assert!(short > 0 && long < short * 2, "{short} -> {long}");
}

// Read every row without predicates. Choose the page and resolve the
// addresses in Rust, independent of the drain's CTEs and indexes.
async fn check_snapshot(
    db: &mut SqliteConnection,
    through: i64,
    limit: i64,
    reach: &mut ReachTracker,
) {
    let mut actual = drain(db, through, limit).await.unwrap();
    let mut changes = sqlx::query("SELECT * FROM workspace_changes")
        .fetch_all(&mut *db)
        .await
        .unwrap();
    changes.sort_by_key(|row| row.get::<i64, _>("position"));
    let high = changes.last().map_or(0, |r| r.get::<i64, _>("position"));
    assert_eq!(actual.high_water.get(), u64::try_from(high).unwrap());
    changes.retain(|row| row.get::<i64, _>("position") > through);
    let beyond = changes.len() > usize::try_from(limit).unwrap();
    changes.truncate(usize::try_from(limit).unwrap());
    actual.changes.sort_by_key(|c| c.position);
    assert_eq!(actual.changes.len(), changes.len());
    for (change, row) in actual.changes.iter().zip(&changes) {
        assert_eq!(
            change.change().unwrap(),
            m::Change {
                change_id: row.get::<String, _>("change_id").parse().unwrap(),
                position: u64::try_from(row.get::<i64, _>("position"))
                    .unwrap()
                    .try_into()
                    .unwrap(),
                item: m::ItemRef::Post(row.get::<String, _>("item_id").parse().unwrap()),
                actor: row.get::<String, _>("actor").parse().unwrap(),
                event: m::ChangeEvent::Posted,
            }
        );
        assert_eq!(
            change.thread_id.as_ref().unwrap().as_str(),
            row.get::<String, _>("thread_id")
        );
        assert_eq!(change.created_at, Some(STAMP.parse().unwrap()));
        assert!(
            change.project_id.is_none() && change.subject_actor.is_none() && change.role.is_none()
        );
    }
    let selected = |id: &str| {
        changes
            .iter()
            .any(|c| c.get::<String, _>("thread_id") == id)
    };
    let mut threads = Vec::new();
    for row in sqlx::query("SELECT * FROM workspace_threads")
        .fetch_all(&mut *db)
        .await
        .unwrap()
    {
        let id = row.get::<String, _>("thread_id");
        if selected(&id) {
            threads.push(m::Thread {
                thread_id: id.parse().unwrap(),
                area_id: key(1).parse().unwrap(),
                title: "Thread".to_owned().try_into().unwrap(),
                creator: key(2).parse().unwrap(),
                state: m::ThreadState::Open,
            });
        }
    }
    threads.sort_by_key(|t| t.thread_id.clone());
    actual.threads.sort_by_key(|t| t.thread_id.clone());
    assert_eq!(actual.threads, threads);
    let mut members = Vec::new();
    let mut excluded_left = false;
    for row in sqlx::query("SELECT * FROM workspace_thread_members")
        .fetch_all(&mut *db)
        .await
        .unwrap()
    {
        let thread = row.get::<String, _>("thread_id");
        if !selected(&thread) {
            continue;
        }
        if row.get::<Option<String>, _>("left_at").is_some() {
            excluded_left = true;
            continue;
        }
        members.push(m::ThreadMember {
            thread_member_id: row.get::<String, _>("thread_member_id").parse().unwrap(),
            thread_id: thread.parse().unwrap(),
            actor_identity_id: row.get::<String, _>("actor_identity_id").parse().unwrap(),
            role: m::MemberRole::Participant,
            notifications: m::NotificationSetting::Off,
            state: m::MembershipState::Joined,
        });
    }
    members.sort_by_key(|m| m.thread_member_id.clone());
    actual.members.sort_by_key(|m| m.thread_member_id.clone());
    assert_eq!(actual.members, members);
    if excluded_left {
        reach.mark("left_member_excluded");
    }

    let mut posts = Vec::new();
    for row in sqlx::query("SELECT * FROM workspace_posts")
        .fetch_all(&mut *db)
        .await
        .unwrap()
    {
        let id = row.get::<String, _>("post_id");
        if changes.iter().any(|c| c.get::<String, _>("item_id") == id) {
            posts.push(m::Post {
                post_id: id.parse().unwrap(),
                thread_id: row.get::<String, _>("thread_id").parse().unwrap(),
                author: key(2).parse().unwrap(),
                body: "Body".to_owned().try_into().unwrap(),
                addressees: serde_json::from_str(&row.get::<String, _>("addressees")).unwrap(),
            });
        }
    }
    posts.sort_by_key(|p| p.post_id.clone());
    actual.posts.sort_by_key(|p| p.post_id.clone());
    assert_eq!(actual.posts, posts);
    if beyond {
        reach.mark("posts_beyond_limit_excluded");
    }
    check_holders(db, &posts, &actual, reach).await;
    if changes.is_empty() {
        reach.mark("empty_pending");
    }
}

async fn check_holders(
    db: &mut SqliteConnection,
    posts: &[m::Post],
    actual: &WorkspaceRows,
    reach: &mut ReachTracker,
) {
    use m::Addressee::{DeliverableRole, ProjectRole};
    let addressed: Vec<_> = posts
        .iter()
        .flat_map(|p| p.addressees.iter().cloned())
        .filter(|a| !matches!(a, m::Addressee::Actor { .. }))
        .collect();
    let mut active = Vec::new();
    let mut ended = false;
    let all_roles = sqlx::query(
        "SELECT project_role_id AS assignment, project_id AS target, role, holder, ended_at FROM workspace_project_roles
         UNION ALL
         SELECT deliverable_role_id, deliverable_id, role, holder, ended_at FROM workspace_deliverable_roles"
    ).fetch_all(db).await.unwrap();
    for row in all_roles {
        let target = row.get::<&str, _>("target");
        let address = match row.get::<&str, _>("role") {
            "lead" => ProjectRole {
                project_id: target.parse().unwrap(),
                role: m::ProjectRole::Lead,
            },
            "advisor" => ProjectRole {
                project_id: target.parse().unwrap(),
                role: m::ProjectRole::Advisor,
            },
            "implementer" => DeliverableRole {
                deliverable_id: target.parse().unwrap(),
                role: m::DeliverableRole::Implementer,
            },
            name => panic!("unexpected assignment {name}"),
        };
        if row.get::<Option<String>, _>("ended_at").is_some() {
            ended |= addressed.contains(&address);
        } else {
            active.push((
                address,
                row.get::<String, _>("assignment"),
                row.get::<String, _>("holder"),
            ));
        }
    }
    let mut observed = Vec::new();
    for role in &actual.project_roles {
        assert_eq!(role.state, m::AssignmentState::Active);
        assert_eq!(role.granted_at, STAMP.parse::<m::Timestamp>().unwrap());
        observed.push((
            ProjectRole {
                project_id: role.project_id.clone(),
                role: role.role,
            },
            role.project_role_id.to_string(),
            role.holder.to_string(),
        ));
    }
    for role in &actual.deliverable_roles {
        assert_eq!(role.state, m::AssignmentState::Active);
        assert_eq!(role.granted_at, STAMP.parse::<m::Timestamp>().unwrap());
        observed.push((
            DeliverableRole {
                deliverable_id: role.deliverable_id.clone(),
                role: role.role,
            },
            role.deliverable_role_id.to_string(),
            role.holder.to_string(),
        ));
    }
    let mut expected: Vec<_> = active
        .iter()
        .filter(|(a, _, _)| addressed.contains(a))
        .cloned()
        .collect();
    expected.sort_by_key(|r| r.1.clone());
    observed.sort_by_key(|r| r.1.clone());
    assert_eq!(observed, expected);
    if ended {
        reach.mark("ended_role_excluded");
    }
    for (a, _, _) in &expected {
        reach.mark(match a {
            ProjectRole { .. } => "project_role_hit",
            DeliverableRole { .. } => "deliverable_role_hit",
            m::Addressee::Actor { .. } => panic!("direct actor in role assignments"),
        });
        if posts
            .iter()
            .filter(|post| post.addressees.contains(a))
            .count()
            > 1
        {
            reach.mark("multi_post_shared_role_dedup");
        }
        if let ProjectRole { project_id, role } = a {
            for (other, _, _) in &active {
                if addressed.contains(other) {
                    continue;
                }
                if let ProjectRole {
                    project_id: id,
                    role: r,
                } = other
                {
                    if id == project_id && r != role {
                        reach.mark("same_project_other_role_excluded");
                    }
                    if id != project_id && r == role {
                        reach.mark("other_project_same_role_excluded");
                    }
                }
            }
        }
    }
    if addressed.iter().any(|a| !active.iter().any(|r| &r.0 == a)) {
        reach.mark("missing_addressed_role");
    }
}

#[test]
fn drain_matches_full_workspace_filtered_in_rust() {
    let mut reach = ReachTracker::new(&[
        "empty_pending",
        "project_role_hit",
        "deliverable_role_hit",
        "same_project_other_role_excluded",
        "other_project_same_role_excluded",
        "missing_addressed_role",
        "ended_role_excluded",
        "left_member_excluded",
        "multi_post_shared_role_dedup",
        "posts_beyond_limit_excluded",
    ]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut db = runtime.block_on(database());
    hegel::Hegel::new(|case: hegel::TestCase| {
        let count = case.draw(gs::integers::<u32>().max_value(12));
        let size = case.draw(gs::integers::<u32>().min_value(2).max_value(5));
        let through = case.draw(
            gs::integers::<i64>()
                .min_value(0)
                .max_value(i64::from(count)),
        );
        let limit = case.draw(gs::integers::<i64>().min_value(1).max_value(250));
        runtime.block_on(async {
            let mut tx = db.begin().await.unwrap();
            seed_assignments(&mut tx, size).await;
            for position in 1..=count {
                let thread = case.draw(gs::integers::<u32>().min_value(10).max_value(11));
                let mut addresses = Vec::new();
                // Reuse a small key space so independent posts can share an assignment.
                for code in case.draw(gs::vecs(gs::integers::<u8>().max_value(7)).max_size(6)) {
                    let n = case.draw(gs::integers::<u32>().min_value(1).max_value(size));
                    addresses.push(match code {
                        0 => project_address(1, m::ProjectRole::Lead),
                        1 => project_address(n, m::ProjectRole::Lead),
                        2 => project_address(n, m::ProjectRole::Advisor),
                        3 => deliverable_address(1, m::DeliverableRole::Implementer),
                        4 => deliverable_address(n, m::DeliverableRole::Implementer),
                        5 => deliverable_address(n, m::DeliverableRole::Reviewer),
                        6 => deliverable_address(n, m::DeliverableRole::Verifier),
                        _ => m::Addressee::Actor {
                            actor_identity_id: key(2).parse().unwrap(),
                        },
                    });
                }
                let encoded = m::encode_json(&addresses).unwrap();
                seed_post(&mut tx, thread, position, &encoded).await;
            }
            check_snapshot(&mut tx, through, limit, &mut reach).await;
            tx.rollback().await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(256).seed(Some(1672)))
    .run();
    eprintln!("drain generated reach {reach:?}");
    reach.assert_all_reached();
}
