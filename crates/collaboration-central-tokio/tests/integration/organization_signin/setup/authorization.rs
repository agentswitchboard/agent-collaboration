use super::support::*;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Real person-link calls and unchanged owning-row assertions propagate fixture failures."
)]
#[tokio::test]
async fn create_replay_requires_current_permission_and_live_floor() -> Result {
    let f = Fixture::new().await?;
    f.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d711";
    assert_eq!(
        create(&f, &owner, operation, "Replay permission", "").await?,
        created(operation, "Replay permission", "")
    );
    let before = all_effects(&f).await?;
    let member = signed::Person::member(A, signed::NOW_SECONDS)?;
    assert_eq!(
        create(&f, &member, operation, "Replay permission", "").await?,
        refused("notPermitted")
    );
    assert!(
        all_effects(&f).await? == before,
        "unauthorized retry revealed or mutated retained state"
    );
    assert_eq!(
        f.post(
            REVISIONS,
            &person_floor(A, signed::OWNER, signed::OWNER_SUBJECT, 5, "inactive")
        )
        .await?
        .status,
        200
    );
    let before = all_effects(&f).await?;
    assert_eq!(
        f.person_upgrade_status(&owner).await?,
        401,
        "a person behind a newer inactive floor is not admitted to retry"
    );
    assert!(
        all_effects(&f).await? == before,
        "revoked owner retry wrote or reserved something"
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The distinct authorized caller must conflict without replacing the retained answer."
)]
#[tokio::test]
async fn different_authorized_person_cannot_reuse_create_operation() -> Result {
    let f = Fixture::new().await?;
    f.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d721";
    let first = create(&f, &owner, operation, "First actor", "").await?;
    assert_eq!(first, created(operation, "First actor", ""));
    let before = durable_effects(&f).await?;
    let mut other = signed::Person::member(A, signed::NOW_SECONDS)?;
    other.permissions = vec!["workspace:create".to_owned()];
    assert_eq!(
        create(&f, &other, operation, "First actor", "").await?,
        refused("conflict")
    );
    assert!(
        durable_effects(&f).await? == before,
        "other actor changed directory, record, ledger or actor map"
    );
    assert_eq!(
        create(&f, &owner, operation, "First actor", "").await?,
        first
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Real Create permission and factor refusals must preserve every owning row."
)]
#[tokio::test]
async fn create_permission_and_factor_refusals_write_nothing() -> Result {
    let f = Fixture::new().await?;
    f.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d751";
    let before = all_effects(&f).await?;
    let member = signed::Person::member(A, signed::NOW_SECONDS)?;
    assert_eq!(
        create(&f, &member, operation, "Guarded", "").await?,
        refused("notPermitted")
    );
    assert!(
        all_effects(&f).await? == before,
        "member without create permission changed owning rows"
    );
    let mut stale = signed::Person::owner(A, signed::NOW_SECONDS)?;
    stale.second_factor_at = Some(signed::NOW_SECONDS - 3_601);
    let mut absent = signed::Person::owner(A, signed::NOW_SECONDS)?;
    absent.second_factor_at = None;
    for person in [&stale, &absent] {
        assert_eq!(
            create(&f, person, operation, "Guarded", "").await?,
            json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":3600}})
        );
        assert!(all_effects(&f).await? == before);
    }
    assert_eq!(
        create(&f, &owner, operation, "Guarded", "").await?,
        created(operation, "Guarded", "")
    );
    f.close().await
}
