use super::{
    OrgFloorState, OrgKekFenceError, OrganizationId, OrganizationRosterPort, read_org_floor_state,
    sync_org_floor_from_ledger, verify_stamped_organization_in_roster,
};
use crate::kek_ledger::{KekLedgerError, KekLedgerPort, KekReservation};
use crate::organization_roster::OrganizationRosterError;
use crate::registry_test_store::MemSqliteStore;
use central_storage::StoreFailure;
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use uuid::Uuid;

struct TestRegistry {
    organization: OrganizationId,
    membership: Result<bool, StoreFailure>,
}

impl OrganizationRosterPort for TestRegistry {
    async fn organization_exists(
        &self,
        id: &OrganizationId,
    ) -> Result<bool, OrganizationRosterError> {
        assert_eq!(id, &self.organization);
        self.membership
            .clone()
            .map_err(OrganizationRosterError::Store)
    }
}

impl KekLedgerPort for TestRegistry {
    async fn write_floor(&self) -> Result<u32, KekLedgerError> {
        assert_eq!(self.membership, Ok(true), "floor read before admission");
        Ok(7)
    }

    async fn reserve(&self, _: u32) -> Result<KekReservation, KekLedgerError> {
        panic!("sync must not reserve a key")
    }

    async fn raise_write_floor(&self, _: u32) -> Result<u32, KekLedgerError> {
        panic!("sync must not raise the ledger floor")
    }

    async fn reservations_committed(&self, _: u32) -> Result<u64, KekLedgerError> {
        panic!("sync must not read reservation counts")
    }
}

struct FixedInputs;

impl Clock for FixedInputs {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(1_861_920_000_000)
    }
}

impl IdSource for FixedInputs {
    fn new_id(&self) -> Uuid {
        Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_d202)
    }
}

async fn empty_org_store() -> (MemSqliteStore, OrganizationId) {
    let org = OrganizationId::try_from("019f0000-0000-7000-8000-00000000d201".to_owned()).unwrap();
    let db = MemSqliteStore(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&db.0)
        .await
        .unwrap();
    (db, org)
}

async fn stamp_organization(db: &MemSqliteStore, org: &OrganizationId) {
    sqlx::query("INSERT INTO signin_organization_identity(id,organization_statement,created_at,updated_at) VALUES (?, 'stamp', 1, 1)")
        .bind(org.as_str()).execute(&db.0).await.unwrap();
}

#[tokio::test]
async fn contract_fence_rejects_a_stamped_organization_missing_from_the_roster() {
    let (db, org) = empty_org_store().await;
    let roster = TestRegistry {
        organization: org.clone(),
        membership: Ok(false),
    };
    verify_stamped_organization_in_roster(&db, &roster, &org)
        .await
        .unwrap();
    stamp_organization(&db, &org).await;
    assert_eq!(
        verify_stamped_organization_in_roster(&db, &roster, &org).await,
        Err(OrgKekFenceError::OrgNotInRoster {
            organization_id: org
        })
    );
}

#[tokio::test]
async fn sync_installs_the_floor_only_after_confirming_stamped_membership() {
    let (db, org) = empty_org_store().await;
    stamp_organization(&db, &org).await;
    let mut registry = TestRegistry {
        organization: org.clone(),
        membership: Ok(false),
    };
    assert_eq!(
        sync_org_floor_from_ledger(&db, &registry, &org, &FixedInputs, &FixedInputs).await,
        Err(OrgKekFenceError::OrgNotInRoster {
            organization_id: org.clone()
        })
    );
    assert_eq!(read_org_floor_state(&db).await, Ok(None));

    registry.membership = Err(StoreFailure::AnswerLost);
    assert_eq!(
        sync_org_floor_from_ledger(&db, &registry, &org, &FixedInputs, &FixedInputs).await,
        Err(OrgKekFenceError::Store {
            failure: StoreFailure::Unavailable
        })
    );
    assert_eq!(read_org_floor_state(&db).await, Ok(None));

    registry.membership = Ok(true);
    let expected = OrgFloorState {
        kek_commit_floor_generation: 7,
        needs_resweep: false,
    };
    assert_eq!(
        sync_org_floor_from_ledger(&db, &registry, &org, &FixedInputs, &FixedInputs).await,
        Ok(expected)
    );
    assert_eq!(read_org_floor_state(&db).await, Ok(Some(expected)));
}
