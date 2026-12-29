use super::{central_migrator, kek_ledger_migrator};

/// Production migrations are contiguous through 0045. Only test-support
/// appends the engine probe after the production catalog.
#[test]
fn production_history_matches_the_approved_catalog_and_test_support_appends_the_probe() {
    let production = sqlx::migrate!("migrations/central")
        .iter()
        .map(|migration| (migration.version, migration.description.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(
        production
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        (1..=45).collect::<Vec<_>>(),
        "{production:?}"
    );
    assert_eq!(production[0].1, "workspace requests");
    assert_eq!(production[1].1, "mail notices timers");
    assert_eq!(production[2].1, "signin authority");
    assert_eq!(production[3].1, "central work attempts");

    assert_eq!(production[4].1, "engine due views");
    assert_eq!(production[5].1, "signin provisioned for engine");

    assert_eq!(production[6].1, "direct message receipts");
    assert_eq!(production[7].1, "machine allowance audit");
    assert_eq!(production[8].1, "engine due entries");
    assert_eq!(production[9].1, "approval requests");
    assert_eq!(production[10].1, "actor identity");
    assert_eq!(production[11].1, "approval applying time");
    assert_eq!(production[12].1, "approval destination request key");
    assert_eq!(production[13].1, "approval destination chain");
    assert_eq!(production[14].1, "approval erasure");
    assert_eq!(production[15].1, "login used client link jtis");
    assert_eq!(production[16].1, "actor machine sessions");
    assert_eq!(production[17].1, "wake delivery and keep warm");
    assert_eq!(production[18].1, "notice window isolation");
    assert_eq!(production[19].1, "s4a wakes");
    assert_eq!(production[20].1, "s4a wake delivery message index");
    assert_eq!(
        production[21].1,
        "workspace collaborations and shared threads"
    );
    assert_eq!(production[22].1, "s4b schedules and runs");
    assert_eq!(production[23].1, "actor switchboard bots");
    assert_eq!(production[24].1, "drop legacy actor identities");
    assert_eq!(production[25].1, "approval provenance and owner decisions");
    assert_eq!(production[26].1, "portable sessions and workspace bots");
    assert_eq!(
        production[27].1,
        "workspace members and durable action approvals"
    );
    assert_eq!(
        production[28].1,
        "keep warm model overrides and session toggles"
    );
    assert_eq!(production[29].1, "session titles");
    assert_eq!(production[30].1, "ticket signing keys and key lifecycle");
    assert_eq!(production[31].1, "workspace auth epoch and revocation log");
    assert_eq!(production[32].1, "mcp control plane");
    assert_eq!(production[33].1, "mail notice items");
    assert_eq!(production[34].1, "workspace drain isolation");
    assert_eq!(production[35].1, "mail and machine lookup indexes");
    assert_eq!(production[36].1, "ticket genesis key provenance");
    assert_eq!(production[37].1, "mcp connect grant redemptions");
    assert_eq!(production[38].1, "open notice indexes");
    assert_eq!(production[39].1, "message wait reason");
    assert_eq!(production[40].1, "session closed state");
    assert_eq!(production[41].1, "late schedule run recovery due");
    assert_eq!(production[42].1, "actor machine sessions by workspace");
    assert_eq!(production[43].1, "direct message still waiting");
    assert_eq!(production[44].1, "machine harness snapshots");
    assert!(
        production
            .iter()
            .all(|(_, description)| description != "engine probe fixture")
    );

    let built = central_migrator()
        .iter()
        .map(|migration| (migration.version, migration.description.to_string()))
        .collect::<Vec<_>>();

    #[cfg(feature = "test-support")]
    assert_eq!(
        built,
        production
            .iter()
            .cloned()
            .chain([(46, "engine probe fixture".to_owned())])
            .collect::<Vec<_>>()
    );
    #[cfg(not(feature = "test-support"))]
    assert_eq!(built, production);
}

#[test]
fn kek_ledger_migrator_has_its_independent_schema_history() {
    use std::fmt::Write as _;
    let migrations = kek_ledger_migrator();
    let history = migrations
        .iter()
        .map(|m| (m.version, m.description.as_ref()))
        .collect::<Vec<_>>();
    assert_eq!(history, [(1, "kek ledger"), (2, "organization roster")]);

    // Rollback builds must recognize the exact same SQLx receipts.
    let checksums = migrations
        .iter()
        .map(|migration| {
            let mut hex = String::new();
            for byte in migration.checksum.iter() {
                write!(&mut hex, "{byte:02x}").unwrap();
            }
            hex
        })
        .collect::<Vec<_>>();
    assert_eq!(
        checksums,
        [
            "bcd6ea8381cb9e768004117d061e245cf944b3b605ed751a11f1315ec42579cf8d3fcc731ff8d0f8351382668e56c1f7",
            "d7c7987661d18d707b3f2c10254907320f04ed6cf64ee3fcd798fd6bfb023e3d728a6ec85cd771c2dee98973f40c7101",
        ]
    );
}

#[cfg(not(target_arch = "wasm32"))]
use sqlx::{Connection, Row, SqliteConnection};

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn workspace_activity_on_empty_and_populated_workspaces() {
    let migrations = super::workspace_migrator();
    assert_eq!(
        migrations.iter().map(|m| m.version).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    migrations.run(&mut db).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(last_activity_at_ms) FROM workspace_threads")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );

    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate::Migrator::with_migrations(migrations.iter().take(1).cloned().collect())
        .run(&mut db)
        .await
        .unwrap();
    let area = "019f0000-0000-7000-8000-000000000001";
    let author = "019f0000-0000-7000-8000-000000000002";
    let empty = "019f0000-0000-7000-8000-000000000003";
    let active = "019f0000-0000-7000-8000-000000000004";
    let created = "2026-01-01T00:00:00.123Z";
    let latest = "2026-01-01T00:00:01.234Z";
    sqlx::query("INSERT INTO workspace_areas VALUES (?1,'Board','','open',?2,?2)")
        .bind(area)
        .bind(created)
        .execute(&mut db)
        .await
        .unwrap();
    for thread in [empty, active] {
        sqlx::query("INSERT INTO workspace_threads VALUES (?1,?2,'Release',?3,'open',?4,?4)")
            .bind(thread)
            .bind(area)
            .bind(author)
            .bind(created)
            .execute(&mut db)
            .await
            .unwrap();
    }
    let preview = "界".repeat(280);
    for (id, at, body) in [
        (
            "019f0000-0000-7000-8000-000000000006",
            latest,
            format!("{preview}!"),
        ),
        (
            "019f0000-0000-7000-8000-000000000005",
            created,
            "first".to_owned(),
        ),
    ] {
        sqlx::query("INSERT INTO workspace_posts VALUES (?1,?2,?3,?4,'[]',?5,?5)")
            .bind(id)
            .bind(active)
            .bind(author)
            .bind(body)
            .bind(at)
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::migrate::Migrator::with_migrations(migrations.iter().take(2).cloned().collect())
        .run(&mut db)
        .await
        .unwrap();
    let rows = sqlx::query_as::<_, (String, i64, i64, Option<String>, Option<String>)>(
        "SELECT thread_id, post_count, last_activity_at_ms, last_post_at, last_post_preview \
         FROM workspace_threads ORDER BY last_activity_at_ms DESC, thread_id DESC",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                active.to_owned(),
                2,
                1767225601234,
                Some(latest.to_owned()),
                Some(preview)
            ),
            (empty.to_owned(), 0, 1767225600123, None, None),
        ]
    );
    // Equal timestamps must advance by descending thread ID, including a zero-post thread.
    sqlx::query("UPDATE workspace_threads SET last_activity_at_ms=?1 WHERE thread_id=?2")
        .bind(1_767_225_601_234_i64)
        .bind(empty)
        .execute(&mut db)
        .await
        .unwrap();
    let first = sqlx::query(include_str!(
        "../../collaboration-central-core/src/person_link_admission/list_threads_first_page.sql"
    ))
    .bind(1_i64)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(first.get::<String, _>("thread_id"), active);
    let next = sqlx::query(include_str!(
        "../../collaboration-central-core/src/person_link_admission/list_threads_after_cursor.sql"
    ))
    .bind(first.get::<i64, _>("last_activity_at_ms"))
    .bind(active)
    .bind(2_i64)
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].get::<String, _>("thread_id"), empty);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workspace_posts")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        2
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn board_pages_and_standing_batches_use_indexed_lookups() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    super::workspace_migrator().run(&mut db).await.unwrap();
    for (query, seek) in [
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!(
                    "../../collaboration-central-core/src/person_link_admission/list_threads_first_page.sql"
                )
            ),
            "SCAN t USING INDEX threads_by_activity",
        ),
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!(
                    "../../collaboration-central-core/src/person_link_admission/list_threads_after_cursor.sql"
                )
            ),
            "SEARCH t USING INDEX threads_by_activity",
        ),
    ] {
        let rows = sqlx::query(query).fetch_all(&mut db).await.unwrap();
        let details = rows
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{details:?}");
        assert!(
            details.iter().any(|line| line.contains(seek)),
            "{details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|line| line.contains("workspace_posts") || line.starts_with("SCAN p "))
        );
        // Seat ordering is local to the correlated subquery. The thread walk must not sort.
        assert!(!rows.iter().any(|row| {
            row.get::<i64, _>("parent") == 0
                && row
                    .get::<String, _>("detail")
                    .contains("TEMP B-TREE FOR ORDER BY")
        }));
    }

    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut db).await.unwrap();
    for (query, required) in [
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../fleet-workspace-access/src/display_actor_records.sql")
            ),
            &["a", "s", "p"][..],
        ),
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../fleet-actor-identity/src/queries/sessions_by_ids.sql")
            ),
            &["s", "d"][..],
        ),
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!(
                    "../../fleet-machine-login/src/queries/read_session_enrollments_batch.sql"
                )
            ),
            &["a", "m"][..],
        ),
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!(
                    "../../fleet-machine-login/src/queries/read_session_workspace_standings_batch.sql"
                )
            ),
            &["w", "a"][..],
        ),
    ] {
        let rows = sqlx::query(query)
            .bind("[]")
            .fetch_all(&mut db)
            .await
            .unwrap();
        let details = rows
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{details:?}");
        for alias in required {
            assert!(
                details
                    .iter()
                    .any(|line| line.starts_with(&format!("SEARCH {alias} USING "))
                        && line.contains("INDEX")
                        && line.contains("=?")),
                "{alias}: {details:?}"
            );
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "message_wait_cost_test.rs"]
mod message_wait_cost;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn cancellation_and_drain_seek_indexed_rows() {
    async fn plan(db: &mut SqliteConnection, query: &'static str) -> Vec<String> {
        let details = sqlx::query(query)
            .fetch_all(db)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get("detail"))
            .collect::<Vec<String>>();
        eprintln!("{details:?}");
        details
    }
    let mut central = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut central).await.unwrap();
    for query in [
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../fleet-mail/src/queries/read_queued_notices_by_threads.sql")
        ),
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!(
                "../../fleet-mail/src/queries/read_queued_notices_by_threads_and_recipients.sql"
            )
        ),
    ] {
        let details = plan(&mut central, query).await;
        for seek in [
            "SEARCH i USING COVERING INDEX mail_notice_items_by_thread",
            "SEARCH m USING INDEX sqlite_autoindex_mail_messages_1",
        ] {
            assert!(
                details.iter().any(|line| line.starts_with(seek)),
                "{details:?}"
            );
        }
        assert!(
            !details
                .iter()
                .any(|line| line.starts_with("SCAN m ") || line == "SCAN m")
        );
    }

    let mut workspace = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    super::workspace_migrator()
        .run(&mut workspace)
        .await
        .unwrap();
    let details = plan(
        &mut workspace,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../collaboration-central-core/src/workspace_sql/drain.sql")
        ),
    )
    .await;
    assert!(
        details.iter().any(|line| line
            .starts_with("SEARCH workspace_changes USING INDEX changes_position (position>?)")),
        "{details:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn connect_grant_receipts_seek_by_jti_and_prune_a_bounded_expiry_prefix() {
    let mut central = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut central).await.unwrap();
    for (query, seeks) in [
        (
            "EXPLAIN QUERY PLAN SELECT 1 FROM mcp_connect_grant_redemptions WHERE jti = ?",
            &[
                "SEARCH mcp_connect_grant_redemptions USING COVERING INDEX sqlite_autoindex_mcp_connect_grant_redemptions_1 (jti=?)",
            ][..],
        ),
        (
            "EXPLAIN QUERY PLAN DELETE FROM mcp_connect_grant_redemptions WHERE rowid IN (SELECT rowid FROM mcp_connect_grant_redemptions WHERE expires_at <= ? ORDER BY expires_at ASC LIMIT 64)",
            &[
                "SEARCH mcp_connect_grant_redemptions USING INTEGER PRIMARY KEY (rowid=?)",
                "SEARCH mcp_connect_grant_redemptions USING COVERING INDEX mcp_connect_grant_redemptions_expiry (expires_at<?)",
            ][..],
        ),
    ] {
        let details = sqlx::query(query)
            .fetch_all(&mut central)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{details:?}");
        for seek in seeks {
            assert!(
                details.iter().any(|line| line == seek),
                "{seek}: {details:?}"
            );
        }
        // The expiry index already yields oldest-first, so LIMIT 64 stops the walk.
        assert!(
            !details
                .iter()
                .any(|line| line.starts_with("SCAN ") || line.contains("TEMP B-TREE")),
            "{details:?}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn prune_floor_and_request_log_prune_seek_indexed_rows() {
    let mut central = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut central).await.unwrap();
    let watermark = "SEARCH mcp_connect_grant_prune_watermark USING INDEX sqlite_autoindex_mcp_connect_grant_prune_watermark_2 (singleton_slot=?)";
    for (query, seeks) in [
        (
            "EXPLAIN QUERY PLAN SELECT pruned_through FROM mcp_connect_grant_prune_watermark WHERE singleton_slot = 'org'",
            vec![watermark],
        ),
        (
            "EXPLAIN QUERY PLAN INSERT INTO mcp_connect_grant_redemptions(jti,person_id,operation_id,ceremony_id,expires_at,redeemed_at) SELECT ?,?,?,?,?,? WHERE NOT EXISTS (SELECT 1 FROM mcp_connect_grant_prune_watermark WHERE singleton_slot = 'org' AND pruned_through >= ?) ON CONFLICT(jti) DO NOTHING",
            vec![watermark],
        ),
        (
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../fleet-request-log/src/queries/prune_central_requests.sql")
            ),
            vec![
                "SEARCH runtime_request_log USING INTEGER PRIMARY KEY (rowid=?)",
                "SEARCH runtime_request_log USING COVERING INDEX request_log_age (created_at<?)",
            ],
        ),
    ] {
        let details = sqlx::query(query)
            .fetch_all(&mut central)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{details:?}");
        for seek in seeks {
            assert!(
                details.iter().any(|line| line == seek),
                "{seek}: {details:?}"
            );
        }
        // The guarded insert reads one literal row; no table is scanned or sorted.
        assert!(
            !details.iter().any(
                |line| (line.starts_with("SCAN ") && line != "SCAN CONSTANT ROW")
                    || line.contains("TEMP B-TREE")
            ),
            "{details:?}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "workspace_positions_test.rs"]
mod workspace_positions_test;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn kek_ledger_creates_all_three_tables_on_an_empty_store() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    kek_ledger_migrator().run(&mut db).await.unwrap();
    let names = sqlx::query_scalar::<_,String>("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name != '_sqlx_migrations' ORDER BY name").fetch_all(&mut db).await.unwrap();
    assert_eq!(
        names,
        [
            "kek_generation_reservations",
            "kek_ledger_floor",
            "organization_roster"
        ]
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn enrollment_keys_snapshot_owners_and_active_ceremonies_have_distinct_uniqueness_rules() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut db).await.unwrap();
    let id = |n: u8| format!("019ac19f-aa00-7000-8000-{n:012x}");
    for (key, enrollment, accepted) in [(1, 11, true), (2, 11, false), (3, 12, true)] {
        let inserted=sqlx::query("INSERT INTO machine_handoff_keys
            (key_id,organization_id,machine_id,enrollment_id,kid,ml_dsa_65_public_key_b64,created_at,updated_at)
            VALUES(?, ?, ?, ?, 'test', 'public', 't', 't')")
            .bind(id(key)).bind(id(20)).bind(id(21)).bind(id(enrollment)).execute(&mut db).await;
        if accepted {
            inserted.unwrap();
        } else {
            assert!(
                inserted
                    .unwrap_err()
                    .as_database_error()
                    .unwrap()
                    .is_unique_violation()
            );
        }
    }
    for (key, owner, accepted) in [
        (4, Some(id(22)), true),
        (5, Some(id(24)), true),
        (10, Some(id(22)), false),
        (11, None, false),
    ] {
        let inserted = sqlx::query(
            "INSERT INTO machine_harness_snapshots
            (snapshot_id,organization_id,machine_id,enrollment_id,router_run_id,harness,
            owner_person_id,snapshot_revision,observed_at_ms,snapshot_json,created_at,updated_at)
            VALUES (?, ?, ?, ?, ?, 'claude', ?, 1, 100, '{}', 't', 't')",
        )
        .bind(id(key))
        .bind(id(20))
        .bind(id(21))
        .bind(id(12))
        .bind(id(23))
        .bind(owner.as_deref())
        .execute(&mut db)
        .await;
        if accepted {
            inserted.unwrap();
        } else {
            let error = inserted.unwrap_err();
            let reason = error.as_database_error().unwrap();
            if owner.is_none() {
                assert!(reason.message().contains(
                    "NOT NULL constraint failed: machine_harness_snapshots.owner_person_id"
                ));
            } else {
                assert!(reason.is_unique_violation());
            }
        }
    }
    for (key, state) in [
        (6, "pending_challenge"),
        (7, "challenge_ready"),
        (8, "envelope_relayed"),
        (9, "expired"),
    ] {
        let inserted=sqlx::query("INSERT INTO machine_onboarding_ceremonies
            (ceremony_id,organization_id,machine_id,enrollment_id,owner_person_id,harness,method,profile_label,
            state,expires_at_ms,created_at,updated_at,router_run_id) VALUES (?, ?, ?, ?, ?, 'claude','setup_token','test', ?, 500,'t','t',?)")
            .bind(id(key)).bind(id(20)).bind(id(21)).bind(id(12)).bind(id(22)).bind(state).bind(id(23)).execute(&mut db).await;
        if key == 6 || key == 9 {
            inserted.unwrap();
        } else {
            assert!(
                inserted
                    .unwrap_err()
                    .as_database_error()
                    .unwrap()
                    .is_unique_violation()
            );
        }
    }
    sqlx::query("UPDATE machine_onboarding_ceremonies SET state='completed' WHERE ceremony_id=?")
        .bind(id(6))
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE machine_onboarding_ceremonies SET state='pending_challenge' WHERE ceremony_id=?",
    )
    .bind(id(9))
    .execute(&mut db)
    .await
    .unwrap();
}

#[path = "session_state_cost_test.rs"]
mod session_state_cost;
