use super::{
    OrgKekFenceError, OrganizationId, OrganizationRosterPort, verify_stamped_organization_in_roster,
};
use crate::organization_roster::OrganizationRosterError;
use crate::registry_test_store::MemSqliteStore;

struct MissingMember(OrganizationId);

impl OrganizationRosterPort for MissingMember {
    async fn organization_exists(
        &self,
        id: &OrganizationId,
    ) -> Result<bool, OrganizationRosterError> {
        assert_eq!(id, &self.0);
        Ok(false)
    }
}

#[tokio::test]
async fn contract_fence_rejects_a_stamped_organization_missing_from_the_roster() {
    let org = OrganizationId::try_from("019f0000-0000-7000-8000-00000000d201".to_owned()).unwrap();
    let db = MemSqliteStore(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&db.0)
        .await
        .unwrap();
    let roster = MissingMember(org.clone());
    verify_stamped_organization_in_roster(&db, &roster, &org)
        .await
        .unwrap();
    sqlx::query("INSERT INTO signin_organization_identity(id,organization_statement,created_at,updated_at) VALUES (?, 'stamp', 1, 1)")
        .bind(org.as_str()).execute(&db.0).await.unwrap();
    assert_eq!(
        verify_stamped_organization_in_roster(&db, &roster, &org).await,
        Err(OrgKekFenceError::OrgNotInRoster {
            organization_id: org
        })
    );
}
