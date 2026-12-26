use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_account_contracts::{
    AdapterPortError::Unavailable, CreditUsagePolicy, PrincipalSlotId, ProjectionId,
    ProjectionReport, ProjectionState,
};
use switchboard_account_store::ProfileProjection;

#[tokio::test]
async fn organization_accounts_and_projections_remain_stored_but_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let person = profile();
    store.save_profile(&person).await.unwrap();
    let projection = ProfileProjection {
        id: ProjectionId::new_v7(2, [1; 10]),
        profile_id: person.profile_id,
        workspace_id: String::from(AccountProfileId::new_v7(2, [2; 10]))
            .parse()
            .unwrap(),
        report: ProjectionReport {
            state: ProjectionState::Projected,
            revision: 2,
            observed_digest: Some("b".repeat(128)),
        },
        error_code: None,
        updated_at_ms: 2,
    };
    store.upsert_projection(&projection).await.unwrap();

    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let id = AccountProfileId::new_v7(2, [3; 10]);
    let key = String::from(id);
    let organization = String::from(AccountProfileId::new_v7(2, [4; 10]));
    let workspace = projection.workspace_id.as_str();
    let projection_key = String::from(ProjectionId::new_v7(2, [5; 10]));
    sqlx::query("INSERT INTO account_profiles
        (id,harness,label,owner_person_id,organization_id,workspace_id,admin_status,created_at,updated_at)
        VALUES (?,'codex','organization',NULL,?,?,'enabled',1,1)")
        .bind(&key).bind(&organization).bind(workspace).execute(&mut raw).await.unwrap();
    sqlx::query(
        "INSERT INTO profile_extension_projections
        (id,profile_id,workspace_id,bundle_revision,state,applied_digest,created_at,updated_at)
        VALUES (?,?,?,1,'projected',?,1,1)",
    )
    .bind(&projection_key)
    .bind(&key)
    .bind(workspace)
    .bind("a".repeat(128))
    .execute(&mut raw)
    .await
    .unwrap();

    let harness = person.harness;
    assert_eq!(
        store.list_profiles(harness).await.unwrap(),
        std::slice::from_ref(&person)
    );
    assert_eq!(store.load_profile(id).await.unwrap(), None);
    assert_eq!(
        store
            .count_organization_accounts(Some(harness))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .count_organization_accounts(Some(AccountHarnessKind::Claude))
            .await
            .unwrap(),
        0
    );
    assert_eq!(store.count_organization_accounts(None).await.unwrap(), 1);
    assert_eq!(
        store.list_projections(harness).await.unwrap(),
        std::slice::from_ref(&projection)
    );

    let mut replacement = person;
    replacement.profile_id = id;
    replacement.label = "organization".to_owned().try_into().unwrap();
    assert_eq!(store.save_profile(&replacement).await, Err(Unavailable));
    assert_eq!(
        store
            .set_admin_status(id, ProfileAdminStatus::Disabled, 3)
            .await,
        Err(Unavailable)
    );
    assert_eq!(
        store
            .set_credit_usage_policy(id, CreditUsagePolicy::Allow, 3)
            .await,
        Err(Unavailable)
    );
    let floor = WeeklyQuotaFloorBps::try_from(500).unwrap();
    assert_eq!(
        store.set_weekly_floor(id, Some(floor), 3).await,
        Err(Unavailable)
    );
    assert_eq!(
        store
            .set_profile_policy(id, None, Some(Some(floor)), 3)
            .await,
        Err(Unavailable)
    );
    let digest = LocalPrincipalDigest::try_from("unused".to_owned()).unwrap();
    assert_eq!(
        store
            .set_principal_digest_and_slot(id, &digest, PrincipalSlotId::new_v7(3, [6; 10]), 3)
            .await,
        Err(Unavailable)
    );
    let mut update = projection.clone();
    update.id = ProjectionId::new_v7(3, [7; 10]);
    update.profile_id = id;
    assert_eq!(store.upsert_projection(&update).await, Err(Unavailable));

    let unchanged = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_profiles p
        JOIN profile_extension_projections x ON x.profile_id=p.id
        WHERE p.id=? AND p.harness='codex' AND p.label='organization' AND p.owner_person_id IS NULL
          AND p.organization_id=? AND p.workspace_id=? AND p.auth_method='oauth'
          AND p.admin_status='enabled' AND p.credit_usage_policy='disallow'
          AND p.principal_slot_id IS NULL AND p.local_principal_digest IS NULL
          AND p.principal_display IS NULL AND p.weekly_quota_floor_bps IS NULL
          AND p.created_at=1 AND p.updated_at=1
          AND x.id=? AND x.workspace_id=p.workspace_id AND x.bundle_revision=1
          AND x.state='projected' AND x.applied_digest=? AND x.error_code IS NULL
          AND x.created_at=1 AND x.updated_at=1",
    )
    .bind(&key)
    .bind(&organization)
    .bind(workspace)
    .bind(&projection_key)
    .bind("a".repeat(128))
    .fetch_one(&mut raw)
    .await
    .unwrap();
    assert_eq!(unchanged, 1);
}
