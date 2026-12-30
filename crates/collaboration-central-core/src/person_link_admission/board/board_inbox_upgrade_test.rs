use super::*;
use fleet_storage_schema::workspace_migrations::workspace_migrator;
use workspace_model::{DeliverableRole, ProjectRole};

async fn upgrade(db: &mut SqliteConnection, through: i64) {
    sqlx::migrate::Migrator::with_migrations(
        workspace_migrator()
            .iter()
            .filter(|m| m.version <= through)
            .cloned()
            .collect(),
    )
    .run(db)
    .await
    .unwrap();
}

async fn insert_post(db: &mut SqliteConnection, position: u32, addresses: &str) {
    sqlx::query("INSERT INTO workspace_posts (post_id,thread_id,author,body,addressees,created_at,updated_at,created_position)
        VALUES (?,?,?,'before upgrade',?,'2026-12-09T00:00:00Z','t',?)")
        .bind(inbox_post(position.into())).bind(MARKED_THREAD).bind(AUTHOR).bind(addresses)
        .bind(position).execute(db).await.unwrap();
}

#[tokio::test]
async fn upgrading_filled_board_recovers_all_three_targets_and_preserves_indexed_posts() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    upgrade(&mut db, 3).await;
    let area = "019a0000-0000-7000-8000-000000000002";
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        INSERT INTO workspace_areas VALUES ('{area}','A','D','open','t','t',1);
        INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at, created_position)
            VALUES ('{MARKED_THREAD}','{area}','T','{AUTHOR}','open','t','t',1);
        INSERT INTO workspace_projects VALUES ('{HISTORY_PROJECT}','{area}','P','D','open','t','t',1);
        INSERT INTO workspace_deliverables VALUES ('{HISTORY_DELIVERABLE}','{HISTORY_PROJECT}','D','t','t',1);
        INSERT INTO workspace_project_roles VALUES ('019a0000-0000-7000-8000-000000000032','{HISTORY_PROJECT}','advisor','{READER}','t',NULL,'t','t',1);
        INSERT INTO workspace_deliverable_roles VALUES ('019a0000-0000-7000-8000-000000000033','{HISTORY_DELIVERABLE}','reviewer','{READER}','t',NULL,'t','t',1);
    "#))).execute(&mut db).await.unwrap();
    let actor = Addressee::Actor {
        actor_identity_id: READER.parse().unwrap(),
    };
    let targets = [
        actor.clone(),
        Addressee::ProjectRole {
            project_id: HISTORY_PROJECT.parse().unwrap(),
            role: ProjectRole::Advisor,
        },
        Addressee::DeliverableRole {
            deliverable_id: HISTORY_DELIVERABLE.parse().unwrap(),
            role: DeliverableRole::Reviewer,
        },
    ];
    for (position, target) in (1..).zip(targets) {
        insert_post(&mut db, position, &encode_json(&[target]).unwrap()).await;
    }
    insert_post(&mut db, 4, "[broken").await;
    insert_post(
        &mut db,
        5,
        r#"[null,"broken",{"kind":"retired"},{"kind":"actor","actorIdentityId":"invalid"}]"#,
    )
    .await;
    upgrade(&mut db, 4).await;
    insert_post(&mut db, 6, &encode_json(&[actor.clone(), actor]).unwrap()).await;
    let indexed = "019a0000-0000-7000-8006-000000000006";
    sqlx::query("INSERT INTO workspace_post_addressees VALUES (?,?,'actor',?,'','t','t')")
        .bind(indexed)
        .bind(inbox_post(6))
        .bind(READER)
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(
        read_ids(&mut db, None).await.unwrap(),
        [inbox_post(6).parse::<PostId>().unwrap()]
    );

    workspace_migrator().run(&mut db).await.unwrap();

    let ids = sqlx::query_scalar::<_, String>(
        "SELECT post_addressee_id FROM workspace_post_addressees ORDER BY post_id",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[3], indexed);
    for id in ids {
        let parsed = uuid::Uuid::parse_str(&id).unwrap();
        assert_eq!(parsed.get_version_num(), 7);
        assert_eq!(parsed.get_variant(), uuid::Variant::RFC4122);
        assert_eq!(parsed.to_string(), id);
    }
    assert_eq!(
        read_ids(&mut db, None).await.unwrap(),
        [6, 3, 2, 1].map(|n| inbox_post(n).parse::<PostId>().unwrap())
    );
}
