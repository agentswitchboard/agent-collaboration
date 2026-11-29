//! A retained create answers only a current, permitted, same-actor caller.
use super::support::*;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Real person-link calls and unchanged owning-row assertions propagate fixture failures."
)]
#[tokio::test]
async fn create_replay_requires_current_permission_and_live_floor() -> Result<()> {
    let f = ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    let operation = operation(0x711);
    assert_eq!(
        create(&f, &owner, &operation, "Replay permission", "").await?,
        created(&operation, "Replay permission", "")
    );
    let before = all_effects(&f).await;
    let member = signed::Person::member(ORG, NOW_SECONDS)?;
    assert_eq!(
        create(&f, &member, &operation, "Replay permission", "").await?,
        refused("notPermitted")
    );
    assert!(
        all_effects(&f).await == before,
        "unauthorized retry revealed or mutated retained state"
    );
    assert_eq!(
        f.post(REVISIONS, &person_revision(5, "inactive")).await.0,
        200
    );
    let before = all_effects(&f).await;
    assert_eq!(
        f.person_upgrade_status(&owner).await?,
        401,
        "a person behind a newer inactive floor is not admitted to retry"
    );
    assert!(
        all_effects(&f).await == before,
        "revoked owner retry wrote or reserved something"
    );
    f.close().await;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The distinct authorized caller must conflict without replacing the retained answer."
)]
#[tokio::test]
async fn different_authorized_person_cannot_reuse_create_operation() -> Result<()> {
    let f = ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    let operation = operation(0x721);
    let first = create(&f, &owner, &operation, "First actor", "").await?;
    assert_eq!(first, created(&operation, "First actor", ""));
    let before = durable_effects(&f).await;
    let mut other = signed::Person::member(ORG, NOW_SECONDS)?;
    other.permissions = vec!["workspace:create".to_owned()];
    assert_eq!(
        create(&f, &other, &operation, "First actor", "").await?,
        refused("conflict")
    );
    assert!(
        durable_effects(&f).await == before,
        "other actor changed directory, record, ledger or actor map"
    );
    assert_eq!(
        create(&f, &owner, &operation, "First actor", "").await?,
        first
    );
    f.close().await;
    Ok(())
}
