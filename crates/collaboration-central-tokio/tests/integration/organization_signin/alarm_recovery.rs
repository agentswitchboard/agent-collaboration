//! The actual private digest HTTP route repairs a missing warm-owner alarm.
use super::support::{Fixture, INSTALLATION, signed};
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch};
use central_storage::{SqlValue, Statement, StoreFailure};
use collaboration_central_conformance::ConformanceResult as TestResult;
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use std::sync::Arc;
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
};
const A: &str = signed::ORGANIZATION;
fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

async fn prepare(f: &Fixture) -> TestResult<(m::Timestamp, Value)> {
    let now = f.clock.utc_now();
    let statement = signed::stamp(A, now.timestamp())?;
    let reply = f.provision(A, &statement).await?;
    if reply.status != 200 {
        return Err("signed provisioning failed".into());
    }
    // Seed the workspace that owns the caller's session before using the real Wake API.
    f.seed_machine().await?;
    let target = workspace_ids::SessionRef {
        machine_id: INSTALLATION.to_owned().try_into()?,
        session_id: "private-digest-alarm-recovery".to_owned().try_into()?,
    };
    let owner = f.runtime(A).await?;
    let runtime = owner.runtime();
    let caller = f.machine_caller("private-digest-alarm-recovery").await?;
    let batch = collaboration_central_conformance::workspace_schema_fixture::seed_workspace_session(
        &runtime.mint()?,
        &runtime.mint()?,
        &target,
        caller.connection().enrollment_id(),
        now,
    );
    if !matches!(
        runtime.statement_host().run_batch(batch).await?,
        BatchOutcome::Applied { .. }
    ) {
        return Err("digest recovery session fixture was refused".into());
    }
    let due = m::Timestamp::from_timestamp((now.timestamp().div_euclid(300) + 2) * 300, 0)
        .ok_or("future wake grid")?;
    let wake = f
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: signed::fresh_request_id(now.timestamp())?.try_into()?,
                operation: CentralMailOperation::SetWake {
                    target,
                    due_at: due,
                    text: "HTTP recovery future wake".to_owned().try_into()?,
                },
            },
        )
        .await?;
    if !matches!(wake,CentralMailResult::Done(CentralMailAnswer::WakeSet { due_at,.. }) if due_at==due)
    {
        return Err("healthy future wake was not actually admitted".into());
    }
    Ok((
        due,
        json!({"digest":signed::digest(&statement),"expiresAt":now.timestamp()-60+signed::LIFETIME_SECONDS,"signingKeyId":"019f0000-0000-7000-8000-00000000aa07"}),
    ))
}
async fn digest(f: &Fixture) -> TestResult<(u16, Value)> {
    let reply = f.digest(A).await?;
    Ok((reply.status, reply.value()?))
}
async fn timer_rows(f: &Fixture) -> TestResult<Vec<Vec<SqlValue>>> {
    let runtime = f.runtime(A).await?;
    Ok(runtime.runtime().statement_host().read(Statement {
        sql:"SELECT wake_id,target,due_at,text,state,created_at,updated_at FROM automation_wakes ORDER BY wake_id",
        args:vec![],
    }).await?.rows)
}
async fn drop_alarm(f: &Fixture) -> TestResult<()> {
    let runtime = f.runtime(A).await?;
    let outcome = runtime
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![],
            alarm: AlarmUpdate::SetFromQuery(Statement {
                sql: "SELECT NULL AS earliest_due",
                args: vec![],
            }),
        })
        .await?;
    if !matches!(outcome, BatchOutcome::Applied { .. }) {
        return Err("native physical alarm drop failed".into());
    }
    Ok(())
}
async fn alarm(f: &Fixture) -> TestResult<Option<i64>> {
    let runtime = f.runtime(A).await?;
    Ok(runtime
        .runtime()
        .statement_host()
        .alarm()
        .map(|at| at.unix_millis()))
}
async fn fail_rearm(f: &Fixture) -> TestResult<()> {
    let runtime = f.runtime(A).await?;
    runtime
        .runtime()
        .statement_host()
        .fail_next_alarm_batch(StoreFailure::Unavailable);
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The real private digest HTTP response must preserve exact stamp facts while rearming the same warm owner's healthy wake."
)]
#[tokio::test]
async fn private_http_digest_rearms_missing_alarm_on_the_same_warm_owner() -> TestResult<()> {
    let f = Fixture::new().await?;
    let (due, expected) = prepare(&f).await?;
    let runtime = f.runtime(A).await?;
    let before = timer_rows(&f).await?;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].get(4), Some(&text("active")));
    assert_eq!(alarm(&f).await?, Some(due.timestamp_millis()));
    drop_alarm(&f).await?;
    assert_eq!(
        alarm(&f).await?,
        None,
        "physical deadline must be absent immediately before private HTTP"
    );
    assert_eq!(digest(&f).await?, (200, expected));
    assert_eq!(alarm(&f).await?, Some(due.timestamp_millis()));
    assert!(
        timer_rows(&f).await? == before,
        "digest recovery must not change the admitted timer row"
    );
    assert!(
        Arc::ptr_eq(&runtime, &f.runtime(A).await?),
        "private HTTP recovery must keep the same native runtime"
    );
    f.close().await?;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "A completion-only alarm fault cannot replace private HTTP digest facts; the next digest on the same owner repairs it."
)]
#[tokio::test]
async fn private_http_digest_preserves_success_when_rearm_fails_then_next_digest_repairs()
-> TestResult<()> {
    let f = Fixture::new().await?;
    let (due, expected) = prepare(&f).await?;
    let runtime = f.runtime(A).await?;
    let before = timer_rows(&f).await?;
    drop_alarm(&f).await?;
    assert_eq!(alarm(&f).await?, None);
    fail_rearm(&f).await?;
    assert_eq!(digest(&f).await?, (200, expected.clone()));
    assert_eq!(
        alarm(&f).await?,
        None,
        "one-shot completion rearm fault must leave the physical alarm missing"
    );
    assert!(timer_rows(&f).await? == before);
    assert_eq!(digest(&f).await?, (200, expected));
    assert_eq!(alarm(&f).await?, Some(due.timestamp_millis()));
    assert!(timer_rows(&f).await? == before);
    assert!(
        Arc::ptr_eq(&runtime, &f.runtime(A).await?),
        "private HTTP recovery must keep the same native runtime"
    );
    f.close().await?;
    Ok(())
}
