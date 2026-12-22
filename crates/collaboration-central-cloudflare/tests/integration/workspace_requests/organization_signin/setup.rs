//! Person-link workspace setup and facts-only expired stamp reads on workerd.
use super::support::*;
use central_storage::SqlValue;
use collaboration_central_conformance::signin_fixtures::{self as signed, NOW_SECONDS};
use serde_json::{Value, json};
use std::time::Duration;

const OPERATION: &str = "019f0000-0000-7000-8000-00000000d701";

mod authorization;
mod ledger_expiry;
mod recovery;
mod retained_wire;
mod support;

async fn owned_rows(fixture: &Fixture) -> Vec<Vec<Vec<SqlValue>>> {
    let mut snapshots = Vec::new();
    for sql in [
        "SELECT * FROM signin_organization_identity ORDER BY id",
        "SELECT * FROM signin_change_records ORDER BY id",
        "SELECT * FROM directory_workspaces ORDER BY workspace_id",
        "SELECT * FROM runtime_request_log ORDER BY request_id",
        "SELECT * FROM admin_used_requests ORDER BY id",
        collaboration_central_conformance::canonical_actor_readback!(
            "SELECT * FROM canonical_actors ORDER BY actor_identity_id"
        ),
    ] {
        snapshots.push(fixture.read(sql).await.rows);
    }
    snapshots
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Real person-link calls and owning-store assertions must fail while fixture errors propagate."
)]
#[tokio::test]
async fn create_lookup_replay_and_name_uniqueness_are_atomic() -> support::Result<()> {
    // Arrange: real sign-in keys, the public person link and current floors.
    let fixture = support::ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;

    // Act: the person's create reaches the owning organization through the link.
    let reply = support::create(&fixture, &owner, OPERATION, "Research", "").await?;

    // Assert: operation identity owns the workspace.
    assert_eq!(reply, support::created(OPERATION, "Research", ""));
    assert_eq!(
        fixture.read("SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records WHERE kind='workspaceCreated')").await.rows,
        vec![vec![support::number(1), support::number(1), support::number(1)]]
    );
    // A member who never joined sees nothing; one who discovers workspaces
    // sees the plain directory entry (DA-R1).
    let mut member = signed::Person::member(ORG, NOW_SECONDS)?;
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
    let before = support::durable_effects(&fixture).await;
    let retried = support::create(&fixture, &owner, OPERATION, "Research", "").await?;
    assert_eq!(retried, reply, "a replay answers the first retained answer");
    assert!(
        support::durable_effects(&fixture).await == before,
        "replay rewrote directory, ledger, audit or actor"
    );
    let changed = support::create(&fixture, &owner, OPERATION, "Different name", "").await?;
    assert_eq!(changed, support::refused("conflict"));
    assert!(support::durable_effects(&fixture).await == before);
    let same_name = support::create(
        &fixture,
        &owner,
        "019f0000-0000-7000-8000-00000000d702",
        "research",
        "",
    )
    .await?;
    assert_eq!(
        same_name,
        support::refused("nameInUse"),
        "canonical name collisions share uniqueness"
    );
    assert_eq!(
        fixture.read("SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records WHERE kind='workspaceCreated'),(SELECT COUNT(*) FROM admin_used_requests)").await.rows,
        vec![vec![support::number(1), support::number(2), support::number(1), support::number(0)]]
    );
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
        .and_then(|records| records.get(1))
        .ok_or("create record missing")?;
    assert_eq!(created.get("requestId"), Some(&json!(OPERATION)));
    assert_eq!(created.get("targetId"), Some(&json!(OPERATION)));
    assert_eq!(
        created.get("origin"),
        Some(
            &json!({"kind":"person","personId":signed::OWNER,"permissionChecked":"workspace:create"})
        )
    );
    fixture.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_digest_returns_verified_facts_but_person_decisions_stay_refused() {
    let fixture = Fixture::new().await;
    let statement = signed::stamp(ORG, NOW_SECONDS).unwrap();
    assert_eq!(fixture.provision_statement(&statement).await.0, 200);
    fixture.floors().await;
    let expires = NOW_SECONDS - 60 + signed::LIFETIME_SECONDS;
    let later = expires + 1;
    fixture
        .clock
        .advance(Duration::from_secs(
            u64::try_from(later - NOW_SECONDS).unwrap(),
        ))
        .unwrap();
    fixture.runtime().await;
    let before = owned_rows(&fixture).await;
    let (status, digest) = fixture.post(DIGEST, &json!({"organizationId":ORG})).await;
    assert_eq!(status, 200, "expired stored facts remain readable");
    assert_eq!(
        digest,
        json!({"digest":signed::digest(&statement),"expiresAt":expires,"signingKeyId":"019f0000-0000-7000-8000-00000000aa07"})
    );
    assert!(expires < later);
    assert_eq!(
        fixture.device_approval().await,
        (503, Value::Null),
        "facts read must not authorize a person's stamped decision"
    );
    assert!(
        owned_rows(&fixture).await == before,
        "facts and refusals changed stamp, change, directory, ledger, proof or actor rows"
    );
    fixture.close().await;
}

#[tokio::test]
async fn not_yet_valid_digest_returns_facts_without_live_authority() {
    let fixture = Fixture::new().await;
    let statement = signed::stamp(ORG, NOW_SECONDS).unwrap();
    assert_eq!(fixture.provision_statement(&statement).await.0, 200);
    fixture.floors().await;
    let before_issuance = NOW_SECONDS - 120;
    fixture
        .clock
        .set_utc(chrono::DateTime::from_timestamp(before_issuance, 0).unwrap());
    fixture.runtime().await;
    let before = owned_rows(&fixture).await;
    let (status, facts) = fixture.post(DIGEST, &json!({"organizationId":ORG})).await;
    assert_eq!(
        status, 200,
        "stored facts remain readable before issuance too"
    );
    assert_eq!(
        facts,
        json!({"digest":signed::digest(&statement),
        "expiresAt":NOW_SECONDS-60+signed::LIFETIME_SECONDS,"signingKeyId":"019f0000-0000-7000-8000-00000000aa07"})
    );
    assert_eq!(
        fixture.device_approval().await,
        (503, Value::Null),
        "facts must not authorize a future organization stamp"
    );
    assert!(owned_rows(&fixture).await == before);
    fixture.close().await;
}
