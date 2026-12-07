//! Owner-approved workspace setup and facts-only expired stamp reads.
use super::support::*;
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-00000000d701";

mod authorization;
mod directory;
mod ledger_expiry;
mod recovery;
mod retained_wire;
mod support;

async fn admission_rows(fixture: &Fixture) -> Result<Vec<Vec<Vec<central_storage::SqlValue>>>> {
    let mut snapshots = Vec::new();
    for sql in [
        "SELECT * FROM directory_workspaces ORDER BY workspace_id",
        "SELECT * FROM runtime_request_log ORDER BY request_id",
        "SELECT * FROM admin_used_requests ORDER BY id",
        collaboration_central_conformance::canonical_actor_readback!(
            "SELECT * FROM canonical_actors ORDER BY actor_identity_id"
        ),
    ] {
        snapshots.push(fixture.rows(A, sql, vec![]).await?);
    }
    Ok(snapshots)
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Real person-link calls and owning-store assertions must fail while fixture errors propagate."
)]
#[tokio::test]
async fn create_lookup_replay_and_name_uniqueness_are_atomic() -> Result {
    // Arrange: real sign-in keys, the public person link and current floors.
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;

    // Act: the person's create reaches the owning organization through the link.
    let reply = support::create(&fixture, &owner, OPERATION, "Research", "").await?;

    // Assert: operation identity owns the workspace.
    assert_eq!(reply, support::created(OPERATION, "Research", ""));
    let rows = fixture.rows(A,
        "SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records WHERE kind='workspaceCreated')", vec![]).await?;
    assert_eq!(rows, vec![vec![number(1)?, number(1)?, number(1)?]]);
    // A member who never joined sees nothing; one who discovers workspaces
    // sees the plain directory entry (DA-R1).
    let mut member = signed::Person::member(A, signed::NOW_SECONDS)?;
    let hidden = fixture
        .person_answer(
            &member,
            "lookupOrganizationWorkspace",
            json!({"workspaceId":OPERATION}),
        )
        .await?;
    assert_eq!(hidden, json!({"result":"absent"}));
    member.permissions.push("workspace:discover".to_owned());
    let lookup = fixture
        .person_answer(
            &member,
            "lookupOrganizationWorkspace",
            json!({"workspaceId":OPERATION}),
        )
        .await?;
    assert_eq!(
        lookup,
        json!({"result":"found","workspace":{
            "workspaceId":OPERATION,"name":"Research","description":"","state":"active"
        }})
    );
    let before = support::durable_effects(&fixture).await?;
    let retried = support::create(&fixture, &owner, OPERATION, "Research", "").await?;
    assert_eq!(retried, reply, "a replay answers the first retained answer");
    assert!(
        support::durable_effects(&fixture).await? == before,
        "replay rewrote directory, ledger, audit or actor"
    );
    let changed = support::create(&fixture, &owner, OPERATION, "Different name", "").await?;
    assert_eq!(changed, support::refused("conflict"));
    assert!(support::durable_effects(&fixture).await? == before);
    let same_name = support::create(
        &fixture,
        &owner,
        "019f0000-0000-7000-8000-00000000d702",
        "Research",
        "",
    )
    .await?;
    assert_eq!(same_name, support::refused("nameInUse"));
    assert_eq!(fixture.rows(A,"SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records WHERE kind='workspaceCreated'),(SELECT COUNT(*) FROM admin_used_requests)",vec![]).await?,vec![vec![number(1)?,number(2)?,number(1)?,number(0)?]]);
    let records = fixture
        .person_answer(
            &owner,
            "readOrganizationChangeRecords",
            json!({"limit":100}),
        )
        .await?;
    let created = records
        .get("records")
        .and_then(Value::as_array)
        .ok_or("audit list missing")?
        .get(1)
        .ok_or("create record missing")?;
    assert_eq!(created.get("requestId"), Some(&json!(OPERATION)));
    assert_eq!(created.get("targetId"), Some(&json!(OPERATION)));
    assert_eq!(
        created.get("origin"),
        Some(
            &json!({"kind":"person","personId":signed::OWNER,"permissionChecked":"workspace:create"})
        )
    );
    fixture.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Facts-only expiry and unchanged authorization are observable test assertions, with opaque stamp comparisons."
)]
#[tokio::test]
async fn expired_digest_returns_verified_facts_but_create_stays_refused() -> Result {
    // Arrange: a genuinely signed stored stamp, then move the one injected clock.
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let statement = signed::stamp(A, signed::NOW_SECONDS)?;
    let expires = signed::NOW_SECONDS - 60 + signed::LIFETIME_SECONDS;
    let later = expires + 1;
    fixture
        .clock
        .advance_to(runtime_primitives::SyncTime::from_unix_millis(later * 1000))
        .await?;
    let before = fixture.snapshot().await?;
    let before_admission = admission_rows(&fixture).await?;

    // Act: this read returns verified facts; it does not grant live standing.
    let digest = fixture.digest(A).await?;
    assert_eq!(digest.status, 200, "expired stored facts remain readable");
    assert_eq!(
        digest.value()?,
        json!({
            "digest":signed::digest(&statement),"expiresAt":expires,"signingKeyId":"stamp-a"
        })
    );
    assert!(expires < fixture.clock_time());
    let owner = signed::Person::owner(A, later)?;
    assert_eq!(
        fixture.person_upgrade_status(&owner).await?,
        503,
        "facts read must not admit a person to create or read"
    );
    assert!(
        fixture.snapshot().await? == before,
        "facts and refusals changed stored rows"
    );
    assert!(
        admission_rows(&fixture).await? == before_admission,
        "facts and refusals changed directory, ledger, proof or actor rows"
    );
    fixture.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Facts and refusal assertions use the real person link while fixture errors propagate."
)]
#[tokio::test]
async fn not_yet_valid_digest_returns_facts_without_live_authority() -> Result {
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let statement = signed::stamp(A, signed::NOW_SECONDS)?;
    let before_issuance = signed::NOW_SECONDS - 120;
    fixture
        .clock
        .set_utc(chrono::DateTime::from_timestamp(before_issuance, 0).ok_or("fixture UTC range")?)
        .await;
    let before = admission_rows(&fixture).await?;
    let identity = fixture.snapshot().await?;
    let reply = fixture.digest(A).await?;
    assert_eq!(
        reply.status, 200,
        "stored facts remain readable before issuance too"
    );
    assert_eq!(
        reply.value()?,
        json!({"digest":signed::digest(&statement),
        "expiresAt":signed::NOW_SECONDS-60+signed::LIFETIME_SECONDS,"signingKeyId":"stamp-a"})
    );
    let owner = signed::Person::owner(A, before_issuance)?;
    assert_eq!(
        fixture.person_upgrade_status(&owner).await?,
        503,
        "facts must not admit a person under a future organization stamp"
    );
    assert!(admission_rows(&fixture).await? == before);
    assert!(fixture.snapshot().await? == identity);
    fixture.close().await
}
