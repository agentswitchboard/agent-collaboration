use super::test_fixtures::{MANAGER, QUINN, W, World, at, person, workspace};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, McpPersonOp, McpPersonRefusal, McpPersonReply,
};
use central_storage::StoreFailure;
use fleet_identity_protocol::UnixSeconds;
use fleet_signin::mcp_connect_grant_token::VerifiedMcpConnectGrant;
use fleet_workspace_access::ActorIdentityPlan;
use workspace_model::mcp_control_plane::McpConnectorId;

const OP: &str = "019f0000-0000-7000-8000-00000000ca01";
const OTHER_OP: &str = "019f0000-0000-7000-8000-00000000ca02";
const JTI: &str = "019f0000-0000-7000-8000-00000000ca03";
const INVALID: McpPersonReply = McpPersonReply::Refused {
    reason: McpPersonRefusal::InvalidConnectGrant,
};

fn request(connector: &McpConnectorId, operation: &str) -> McpPersonOp {
    McpPersonOp::StartAccountConnect {
        operation_id: operation.parse().unwrap(),
        connector_id: connector.clone(),
        ownership: AccountOwnership::OrgShared {},
        reconnect_account_id: None,
        connect_grant_token: "synthetic-grant".into(),
    }
}

async fn start(
    world: &World,
    connector: &McpConnectorId,
    operation: &str,
    scope: Option<&str>,
    elapsed_ms: i64,
) -> Result<McpPersonReply, StoreFailure> {
    start_grant(world, connector, operation, JTI, scope, elapsed_ms).await
}

async fn start_grant(
    world: &World,
    connector: &McpConnectorId,
    operation: &str,
    jti: &str,
    scope: Option<&str>,
    elapsed_ms: i64,
) -> Result<McpPersonReply, StoreFailure> {
    let expires_at = at(0).timestamp() + 60;
    start_expiring(
        world, connector, operation, jti, scope, expires_at, elapsed_ms,
    )
    .await
}

/// Present a verified grant for `jti` that expires at `expires_at` (Unix
/// seconds), on a plane whose clock reads `at(elapsed_ms)`.
async fn start_expiring(
    world: &World,
    connector: &McpConnectorId,
    operation: &str,
    jti: &str,
    scope: Option<&str>,
    expires_at: i64,
    elapsed_ms: i64,
) -> Result<McpPersonReply, StoreFailure> {
    let proof = VerifiedMcpConnectGrant::for_test(
        jti.parse().unwrap(),
        person(QUINN),
        world.organization.clone(),
        scope.map(workspace),
        UnixSeconds(expires_at),
    );
    let actor = ActorIdentityPlan {
        actor: "019f0000-0000-7000-8000-0000000ac701".parse().unwrap(),
        statements: Vec::new(),
    };
    world
        .plane()
        .execute_person_write(
            &person(QUINN),
            MANAGER,
            request(connector, operation),
            actor,
            at(elapsed_ms),
            Some(Ok(proof)),
        )
        .await
}

async fn assert_counts(world: &World, n: i64) {
    for sql in [
        "SELECT count(*) FROM mcp_connect_grant_redemptions",
        "SELECT count(*) FROM mcp_connected_accounts",
        "SELECT count(*) FROM runtime_request_log",
    ] {
        assert_eq!(world.store.count(sql).await, n, "{sql}");
    }
}

#[tokio::test]
async fn connect_grant_is_required_even_for_direct_dispatch() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let operation = request(&connector, OP);
    let mut wire = serde_json::to_value(&operation).unwrap();
    assert_eq!(
        wire.as_object_mut()
            .unwrap()
            .remove("connectGrantToken")
            .unwrap(),
        "synthetic-grant"
    );
    assert!(serde_json::from_value::<McpPersonOp>(wire).is_err());
    assert_eq!(
        world
            .plane()
            .execute_person_op(&person(QUINN), MANAGER, operation, at(0))
            .await
            .unwrap(),
        INVALID
    );
    assert_counts(&world, 0).await;
}

#[tokio::test]
async fn connect_grant_scope_and_in_turn_expiry_precede_redemption() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    assert_eq!(
        start(&world, &connector, OP, Some(W), 0).await.unwrap(),
        INVALID
    );
    assert_eq!(
        start(&world, &connector, OP, None, 60_000).await.unwrap(),
        INVALID
    );
    assert_counts(&world, 0).await;
    assert!(matches!(
        start(&world, &connector, OP, None, 59_999).await.unwrap(),
        McpPersonReply::CeremonyPrepared { .. }
    ));
    assert_counts(&world, 1).await;
}

#[tokio::test]
async fn connect_grant_rollback_lost_answer_and_new_operation_replay() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    world.store.fail_next_before_commit();
    assert_eq!(
        start(&world, &connector, OP, None, 0).await,
        Err(StoreFailure::Unavailable)
    );
    assert_counts(&world, 0).await;
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        start(&world, &connector, OP, None, 1).await,
        Err(StoreFailure::AnswerLost)
    );
    assert_counts(&world, 1).await;
    assert_eq!(
        start(&world, &connector, OTHER_OP, None, 2).await.unwrap(),
        INVALID
    );
    let McpPersonReply::CeremonyPrepared { ceremony } =
        start(&world, &connector, OP, None, 60_000).await.unwrap()
    else {
        panic!("lost answer not recovered")
    };
    assert_eq!(
        world
            .store
            .text("SELECT ceremony_id FROM mcp_connect_grant_redemptions")
            .await,
        ceremony.ceremony_id.to_string()
    );
    assert_eq!(
        world
            .store
            .text("SELECT pending_ceremony_id FROM mcp_connected_accounts")
            .await,
        ceremony.ceremony_id.to_string()
    );
    assert_counts(&world, 1).await;
}

#[tokio::test]
async fn connect_grant_racing_redemption_rolls_back_the_loser() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let loser = Box::pin(
        world
            .store
            .interleaved(start(&world, &connector, OP, None, 1), async {
                assert!(matches!(
                    start(&world, &connector, OTHER_OP, None, 2).await.unwrap(),
                    McpPersonReply::CeremonyPrepared { .. }
                ));
            }),
    )
    .await
    .unwrap();
    assert_eq!(loser, INVALID);
    assert_eq!(
        world
            .store
            .text("SELECT operation_id FROM mcp_connect_grant_redemptions")
            .await,
        OTHER_OP
    );
    assert_counts(&world, 1).await;
}

/// Receipts `RCPT-n` with the given expiries, seeded below the plane.
async fn seed_receipts(world: &World, expiries: impl IntoIterator<Item = i64>) {
    let values = expiries
        .into_iter()
        .enumerate()
        .map(|(n, expires_at)| {
            format!(
                "('019f0000-0000-7000-8000-{n:012x}','{QUINN}','{OTHER_OP}','019f0000-0000-7000-8000-00000000cb00',{expires_at},'2026-12-10T09:00:00.000Z')"
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    world
        .store
        .seed(&format!(
            "INSERT INTO mcp_connect_grant_redemptions(jti,person_id,operation_id,ceremony_id,expires_at,redeemed_at) VALUES {values}"
        ))
        .await;
}

async fn receipt_expiries(world: &World) -> Vec<i64> {
    let mut expiries = Vec::new();
    for n in 0..world
        .store
        .count("SELECT count(*) FROM mcp_connect_grant_redemptions")
        .await
    {
        expiries.push(
            world
                .store
                .count(&format!(
                    "SELECT expires_at FROM mcp_connect_grant_redemptions ORDER BY expires_at, jti LIMIT 1 OFFSET {n}"
                ))
                .await,
        );
    }
    expiries
}

/// Each redemption removes at most 64 receipts that can no longer verify,
/// oldest first. A receipt expiring exactly now is dead (`now < exp` fails);
/// one second later it still guards a live grant and stays.
#[tokio::test]
async fn redemption_prunes_at_most_64_dead_receipts_oldest_first() {
    let world = World::new().await;
    let now = at(0).timestamp();
    // 70 dead receipts (now-70 ..= now-1), one at the boundary, three live.
    let dead = (now - 70..now).chain([now]).collect::<Vec<_>>();
    let live = [now + 1, now + 30, now + 3600];
    seed_receipts(&world, dead.iter().copied().chain(live)).await;

    let connector = world.org_connector().await;
    assert!(matches!(
        start(&world, &connector, OP, None, 0).await.unwrap(),
        McpPersonReply::CeremonyPrepared { .. }
    ));
    // The 64 oldest are gone; the 7 youngest dead, the live ones and the new
    // receipt (now + 60) remain.
    let mut expected = dead[64..].to_vec();
    expected.extend([now + 1, now + 30, now + 60, now + 3600]);
    assert_eq!(receipt_expiries(&world).await, expected);

    let second = world.org_connector().await;
    assert!(matches!(
        start_grant(
            &world,
            &second,
            OTHER_OP,
            "019f0000-0000-7000-8000-00000000ca04",
            None,
            0
        )
        .await
        .unwrap(),
        McpPersonReply::CeremonyPrepared { .. }
    ));
    assert_eq!(
        receipt_expiries(&world).await,
        [now + 1, now + 30, now + 60, now + 60, now + 3600]
    );
    // The surviving receipt still refuses its grant.
    assert_eq!(
        start(
            &world,
            &connector,
            "019f0000-0000-7000-8000-00000000ca05",
            None,
            0
        )
        .await
        .unwrap(),
        INVALID
    );
}

/// A clock that steps back after a prune cannot reopen a spent grant. G1's
/// receipt is pruned once the clock reaches G1's expiry. With the clock back
/// one second, a fresh plane (as after a runtime restart) must still refuse
/// G1 under a new operation, write nothing, and keep the floor where it was.
#[tokio::test]
async fn a_backward_clock_after_a_prune_cannot_reopen_a_spent_grant() {
    let world = World::new().await;
    let expiry = at(0).timestamp() + 60;
    let g1 = "019f0000-0000-7000-8000-00000000cd01";
    let prepared = |reply: McpPersonReply| matches!(reply, McpPersonReply::CeremonyPrepared { .. });
    let floor = "SELECT pruned_through FROM mcp_connect_grant_prune_watermark";

    // 1. G1 (expires at T) is redeemed one second before T.
    let first = world.org_connector().await;
    assert!(prepared(
        start_expiring(&world, &first, OP, g1, None, expiry, 59_000)
            .await
            .unwrap()
    ));
    // 2. G2 (expires at T + 60) is redeemed at T; G1's receipt is pruned.
    let second = world.org_connector().await;
    assert!(prepared(
        start_expiring(
            &world,
            &second,
            OTHER_OP,
            "019f0000-0000-7000-8000-00000000cd02",
            None,
            expiry + 60,
            60_000,
        )
        .await
        .unwrap()
    ));
    assert_eq!(
        world
            .store
            .count(&format!(
                "SELECT count(*) FROM mcp_connect_grant_redemptions WHERE jti='{g1}'"
            ))
            .await,
        0
    );
    assert_eq!(world.store.count(floor).await, expiry);
    let spent = (
        world
            .store
            .count("SELECT count(*) FROM mcp_connect_grant_redemptions")
            .await,
        world
            .store
            .count("SELECT count(*) FROM mcp_connected_accounts")
            .await,
        world
            .store
            .count("SELECT count(*) FROM runtime_request_log")
            .await,
    );

    // 3 and 4. A new plane whose clock reads T - 1: G1 under a new operation,
    // on a connector with no account yet, is refused and writes nothing.
    let third = world.org_connector().await;
    assert_eq!(
        start_expiring(
            &world,
            &third,
            "019f0000-0000-7000-8000-00000000cd03",
            g1,
            None,
            expiry,
            59_000,
        )
        .await
        .unwrap(),
        INVALID
    );
    assert_eq!(
        (
            world
                .store
                .count("SELECT count(*) FROM mcp_connect_grant_redemptions")
                .await,
            world
                .store
                .count("SELECT count(*) FROM mcp_connected_accounts")
                .await,
            world
                .store
                .count("SELECT count(*) FROM runtime_request_log")
                .await,
        ),
        spent
    );

    // 5. A fresh G3 (expires at T + 59) still redeems at T - 1, and the floor
    // stays at T rather than following the clock back.
    assert!(prepared(
        start_expiring(
            &world,
            &third,
            "019f0000-0000-7000-8000-00000000cd04",
            "019f0000-0000-7000-8000-00000000cd05",
            None,
            expiry + 59,
            59_000,
        )
        .await
        .unwrap()
    ));
    assert_eq!(world.store.count(floor).await, expiry);
}

#[cfg(not(target_arch = "wasm32"))]
mod query_cost {
    use super::super::connect_grant_redemption::{
        plan_prune_expired_redemptions, plan_redemption, redeemed_lookup,
    };
    use super::*;
    use central_storage::{SqlValue, Statement};
    use sqlx::{Connection, Executor, SqliteConnection};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MISS: &str = "019f0000-0000-7000-8000-00000000cc01";
    const LATE: &str = "019f0000-0000-7000-8000-00000000cc02";

    fn bound(
        statement: Statement,
    ) -> sqlx::query::Query<'static, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
        let mut query = sqlx::query(statement.sql);
        for value in statement.args {
            query = match value {
                SqlValue::Null => query.bind(Option::<String>::None),
                SqlValue::Integer(value) => query.bind(value.get()),
                SqlValue::Text(value) => query.bind(value),
                SqlValue::Blob(value) => query.bind(value),
            };
        }
        query
    }

    async fn run(db: &mut SqliteConnection, statement: Statement) -> u64 {
        bound(statement).execute(db).await.unwrap().rows_affected()
    }

    async fn found(db: &mut SqliteConnection, statement: Statement) -> usize {
        bound(statement).fetch_all(db).await.unwrap().len()
    }

    /// `size` dead receipts, then one live receipt inserted last.
    async fn receipts(size: i64, now: i64) -> SqliteConnection {
        let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        fleet_storage_schema::workspace_migrations::central_migrator()
            .run(&mut db)
            .await
            .unwrap();
        let mut tx = db.begin().await.unwrap();
        for n in 0..size {
            sqlx::query("INSERT INTO mcp_connect_grant_redemptions VALUES (?,?,?,?,?,?)")
                .bind(format!("019f0000-0000-7000-8000-{n:012x}"))
                .bind(QUINN)
                .bind(OTHER_OP)
                .bind("019f0000-0000-7000-8000-00000000cb00")
                .bind(now - 1 - (n % 600))
                .bind("2026-12-10T09:00:00.000Z")
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO mcp_connect_grant_redemptions VALUES (?,?,?,?,?,?)")
            .bind(LATE)
            .bind(QUINN)
            .bind(OP)
            .bind("019f0000-0000-7000-8000-00000000cb01")
            .bind(now + 60)
            .bind("2026-12-10T10:00:00.000Z")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        db
    }

    async fn metered<T>(
        db: &mut SqliteConnection,
        measured: impl AsyncFnOnce(&mut SqliteConnection) -> T,
    ) -> (usize, T) {
        let steps = Arc::new(AtomicUsize::new(0));
        let meter = steps.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                meter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let outcome = measured(db).await;
        db.lock_handle().await.unwrap().remove_progress_handler();
        (steps.load(Ordering::Relaxed), outcome)
    }

    /// The receipt lookup (late hit and miss) and the prune + redeem batch
    /// cost the same with 100 or 5,000 dead receipts behind them.
    #[tokio::test]
    async fn receipt_lookup_and_bounded_prune_do_not_grow_with_the_backlog() {
        let now = at(0);
        let grant = VerifiedMcpConnectGrant::for_test(
            "019f0000-0000-7000-8000-00000000cc03".parse().unwrap(),
            person(QUINN),
            "019f0000-0000-7000-8000-000000000001"
                .to_owned()
                .try_into()
                .unwrap(),
            None,
            UnixSeconds(now.timestamp() + 60),
        );
        let (mut hit, mut miss, mut write) = (Vec::new(), Vec::new(), Vec::new());
        for size in [100, 5000] {
            let mut db = receipts(size, now.timestamp()).await;
            let (work, rows) =
                metered(&mut db, async |db| found(db, redeemed_lookup(LATE)).await).await;
            assert_eq!(rows, 1);
            hit.push(work);
            let (work, rows) =
                metered(&mut db, async |db| found(db, redeemed_lookup(MISS)).await).await;
            assert_eq!(rows, 0);
            miss.push(work);
            let (work, affected) = metered(&mut db, async |db| {
                db.execute("BEGIN IMMEDIATE").await.unwrap();
                let pruned = run(db, plan_prune_expired_redemptions(now).unwrap().statement).await;
                let redeemed = run(
                    db,
                    plan_redemption(
                        &grant,
                        &OP.parse().unwrap(),
                        &"019f0000-0000-7000-8000-00000000cb02".parse().unwrap(),
                        now,
                    )
                    .unwrap()
                    .statement,
                )
                .await;
                db.execute("COMMIT").await.unwrap();
                (pruned, redeemed)
            })
            .await;
            assert_eq!(affected, (64, 1));
            write.push(work);
            let remaining: i64 =
                sqlx::query_scalar("SELECT count(*) FROM mcp_connect_grant_redemptions")
                    .fetch_one(&mut db)
                    .await
                    .unwrap();
            assert_eq!(remaining, size - 64 + 2);
        }
        eprintln!("connect grant VM steps hit {hit:?} miss {miss:?} prune+redeem {write:?}");
        for work in [&hit, &miss, &write] {
            assert!(work[0] > 0 && work[1] < work[0] * 2, "{work:?}");
        }
    }

    /// `size` dead receipts, then one live receipt `LATE` inserted last,
    /// seeded through the store before any metering starts.
    async fn seed_backlog(world: &World, size: usize, now: i64) {
        let rows = (0..size)
            .map(|n| {
                let expires_at = now - 1 - i64::try_from(n % 600).unwrap();
                format!(
                    "('019f0000-0000-7000-8000-{n:012x}','{QUINN}','{OTHER_OP}','019f0000-0000-7000-8000-00000000cb00',{expires_at},'2026-12-10T09:00:00.000Z')"
                )
            })
            .collect::<Vec<_>>();
        for chunk in rows.chunks(500) {
            world
                .store
                .seed(&format!(
                    "INSERT INTO mcp_connect_grant_redemptions(jti,person_id,operation_id,ceremony_id,expires_at,redeemed_at) VALUES {}",
                    chunk.join(",")
                ))
                .await;
        }
        world
            .store
            .seed(&format!(
                "INSERT INTO mcp_connect_grant_redemptions(jti,person_id,operation_id,ceremony_id,expires_at,redeemed_at) VALUES ('{LATE}','{QUINN}','{OTHER_OP}','019f0000-0000-7000-8000-00000000cb01',{},'2026-12-10T10:00:00.000Z')",
                now + 60
            ))
            .await;
    }

    /// `size` request-log answers past the 24-hour retention, oldest first, and
    /// three retained ones, so the request-log prune also faces a backlog.
    async fn seed_request_log_backlog(world: &World, size: usize) {
        let row =
            |id: String, at: String| format!("('{id}','{QUINN}','digest','{{}}','{at}','{at}')");
        let rows = (0..size)
            .map(|n| {
                let at = format!(
                    "2026-12-08T{:02}:{:02}:{:02}.000Z",
                    n / 3600,
                    n / 60 % 60,
                    n % 60
                );
                row(format!("019f0000-0000-7000-9000-{n:012x}"), at)
            })
            .chain((0..3).map(|n| {
                row(
                    format!("019f0000-0000-7000-9001-{n:012x}"),
                    format!("2026-12-10T09:3{n}:00.000Z"),
                )
            }))
            .collect::<Vec<_>>();
        for chunk in rows.chunks(500) {
            world
                .store
                .seed(&format!(
                    "INSERT INTO runtime_request_log(request_id,caller,content_digest,answer,created_at,updated_at) VALUES {}",
                    chunk.join(",")
                ))
                .await;
        }
    }

    /// Expired and retained request-log answers, by the 24-hour cutoff.
    async fn request_log_ages(world: &World) -> (i64, i64) {
        let expired = "SELECT count(*) FROM runtime_request_log WHERE created_at < '2026-12-09'";
        let retained = "SELECT count(*) FROM runtime_request_log WHERE created_at > '2026-12-09'";
        (
            world.store.count(expired).await,
            world.store.count(retained).await,
        )
    }

    async fn written_rows(world: &World) -> (i64, i64, i64) {
        (
            world
                .store
                .count("SELECT count(*) FROM mcp_connect_grant_redemptions")
                .await,
            world
                .store
                .count("SELECT count(*) FROM mcp_connected_accounts")
                .await,
            world
                .store
                .count("SELECT count(*) FROM runtime_request_log")
                .await,
        )
    }

    /// The whole person write, from live authority through replay lookup,
    /// connector and receipt reads to the one committed batch, costs the same
    /// with 100 or 5,000 dead receipts and 100 or 5,000 expired request-log
    /// answers behind it. Each prune removes at most 64 and never a live row.
    /// A replay refused against the late live receipt writes nothing.
    #[tokio::test]
    async fn whole_connect_call_cost_does_not_grow_with_the_backlog() {
        let now = at(0).timestamp();
        let (mut redeem, mut replay) = (Vec::new(), Vec::new());
        for size in [100, 5000] {
            let world = World::new().await;
            let connector = world.org_connector().await;
            seed_backlog(&world, size, now).await;
            seed_request_log_backlog(&world, size).await;
            let (seeded, _, _) = written_rows(&world).await;
            let live_receipts = world
                .store
                .count(&format!(
                    "SELECT count(*) FROM mcp_connect_grant_redemptions WHERE expires_at > {now}"
                ))
                .await;
            assert_eq!(
                request_log_ages(&world).await,
                (i64::try_from(size).unwrap(), 3)
            );

            let (work, reply) = Box::pin(
                world
                    .store
                    .vm_steps(start_grant(&world, &connector, OP, JTI, None, 0)),
            )
            .await;
            assert!(
                matches!(reply.unwrap(), McpPersonReply::CeremonyPrepared { .. }),
                "{size}"
            );
            // 64 dead receipts and 64 expired answers pruned in the same batch
            // that redeems one receipt and retains one answer; live rows stay.
            assert_eq!(written_rows(&world).await.0, seeded - 64 + 1);
            assert_eq!(
                world
                    .store
                    .count(&format!(
                        "SELECT count(*) FROM mcp_connect_grant_redemptions WHERE expires_at > {now}"
                    ))
                    .await,
                live_receipts + 1
            );
            assert_eq!(
                request_log_ages(&world).await,
                (i64::try_from(size).unwrap() - 64, 3 + 1)
            );
            redeem.push(work);

            let batches = world.store.committed_batches.load(Ordering::SeqCst);
            let before = written_rows(&world).await;
            let (work, reply) = Box::pin(world.store.vm_steps(start_grant(
                &world,
                &connector,
                "019f0000-0000-7000-8000-00000000ca06",
                LATE,
                None,
                0,
            )))
            .await;
            assert_eq!(reply.unwrap(), INVALID, "{size}");
            assert_eq!(
                world.store.committed_batches.load(Ordering::SeqCst),
                batches
            );
            assert_eq!(written_rows(&world).await, before);
            replay.push(work);
        }
        eprintln!("whole connect call VM steps redeem {redeem:?} replay refusal {replay:?}");
        for work in [&redeem, &replay] {
            assert!(work[0] > 0 && work[1] < work[0] * 2, "{work:?}");
        }
    }
}
