use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use workspace_model::NoticeCadence;

const PRESENCE: &str =
    include_str!("../../../collaboration-central-core/src/retention/retired_wake_presence.sql");

async fn upgrade(rows: i64) -> Result<usize, Box<dyn std::error::Error>> {
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    let catalog = sqlx::migrate!("migrations/central");
    sqlx::migrate::Migrator::with_migrations(
        catalog
            .iter()
            .take_while(|m| m.version <= 44)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await?;
    for (n, cadence) in ["m15", "m25", "m55"].into_iter().enumerate() {
        sqlx::query("INSERT INTO actor_identities(actor_id,actor_kind,notice_cadence,created_at,updated_at) VALUES (?1,'session',?2,'2026-12-28T10:00:00Z','2026-12-28T10:00:00Z')").bind(format!("019f0000-0000-7000-8001-{n:012}")).bind(cadence).execute(&mut db).await?;
    }
    sqlx::query("INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES ('019f0000-0000-7000-8002-000000000001','{}','2026-12-28T10:00:00Z','wake','active','2026-12-28T10:00:00Z','2026-12-28T10:00:00Z')").execute(&mut db).await?;
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
 INSERT INTO automation_wake_deliveries(delivery_id,wake_id,occurrence_id,mail_message_id,covered_through_at,state,attempt_count,state_json,handoff_json,created_at,updated_at)
 SELECT printf('019f0000-0000-7000-8003-%012d',n),'019f0000-0000-7000-8002-000000000001',printf('019f0000-0000-7000-8004-%012d',n),printf('019f0000-0000-7000-8005-%012d',n),'2026-12-28T10:00:00Z','retired',2,'{}','{}','2026-12-28T10:00:00Z','2026-12-28T10:00:00Z' FROM ids").bind(rows).execute(&mut db).await?;
    catalog.run(&mut db).await?;
    let cadences = sqlx::query_scalar::<_, String>(
        "SELECT notice_cadence FROM actor_identities ORDER BY actor_id",
    )
    .fetch_all(&mut db)
    .await?;
    assert_eq!(cadences, ["m10", "m25", "m55"]);
    assert_eq!(
        serde_json::from_value::<NoticeCadence>(serde_json::Value::String(
            cadences.first().ok_or("missing cadence")?.clone()
        ))?,
        NoticeCadence::M10
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM automation_wake_deliveries")
            .fetch_one(&mut db)
            .await?,
        rows
    );
    let details = sqlx::query(concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("../../../collaboration-central-core/src/retention/retired_wake_presence.sql")
    ))
    .fetch_all(&mut db)
    .await?
    .into_iter()
    .map(|row| row.get::<String, _>("detail"))
    .collect::<Vec<_>>();
    assert!(
        details
            .iter()
            .any(|line| line.contains("wake_deliveries_retired_idx")),
        "{details:?}"
    );
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    db.lock_handle().await?.set_progress_handler(1, move || {
        counter.fetch_add(1, Ordering::Relaxed);
        true
    });
    assert_eq!(
        sqlx::query_scalar::<_, i64>(PRESENCE)
            .fetch_one(&mut db)
            .await?,
        1
    );
    db.lock_handle().await?.remove_progress_handler();
    let cost = steps.load(Ordering::Relaxed);
    eprintln!("retired={rows} steps={cost} plan={details:?}");
    assert!(cost > 0);
    Ok(cost)
}
#[tokio::test]
async fn upgrade_from_44_preserves_actors_and_retired_wakes_with_constant_presence_cost() {
    assert_eq!(upgrade(100).await.unwrap(), upgrade(5000).await.unwrap());
}

const ACTOR_INSERTS: [&str; 3] = [
    include_str!("../../../fleet-actor-identity/src/queries/insert_session_actor.sql"),
    include_str!("../../../fleet-actor-identity/src/queries/insert_person_actor_identity.sql"),
    include_str!(
        "../../../collaboration-central-core/src/workspace_bot_sql/insert_actor_identity_bot.sql"
    ),
];

async fn insert_cost(rows: i64) -> Result<[usize; 3], Box<dyn std::error::Error>> {
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    sqlx::migrate!("migrations/central").run(&mut db).await?;
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
        INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8006-%012d',n),'session','2026-12-28T10:00:00Z','2026-12-28T10:00:00Z' FROM ids")
        .bind(rows).execute(&mut db).await?;
    let mut counts = [0; 3];
    for (index, sql) in ACTOR_INSERTS.into_iter().enumerate() {
        let id = format!("019f0000-0000-7000-8007-{index:012}");
        let timestamp = "2026-12-29T10:00:00Z";
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .bind(&id)
            .bind(timestamp)
            .bind(timestamp)
            .fetch_all(&mut db)
            .await?;
        assert!(plan.is_empty(), "a VALUES insert should have no read plan");
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        db.lock_handle().await?.set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
        let result = sqlx::query(sql)
            .bind(&id)
            .bind(timestamp)
            .bind(timestamp)
            .execute(&mut db)
            .await?;
        db.lock_handle().await?.remove_progress_handler();
        *counts.get_mut(index).ok_or("unexpected insert")? = count.load(Ordering::Relaxed);
        assert_eq!(result.rows_affected(), 1);
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "SELECT notice_cadence FROM actor_identities WHERE actor_id=?"
            )
            .bind(&id)
            .fetch_one(&mut db)
            .await?,
            "m10"
        );
    }
    eprintln!("actor inserts rows={rows} steps={counts:?} read plans empty");
    Ok(counts)
}

#[tokio::test]
async fn notice_cadence_is_explicit_on_each_actor_insert_with_bounded_cost() {
    let small = insert_cost(100).await.unwrap();
    let large = insert_cost(5000).await.unwrap();
    for (a, b) in small.into_iter().zip(large) {
        assert!(a > 0 && b > 0 && b < 2 * a);
    }
}
