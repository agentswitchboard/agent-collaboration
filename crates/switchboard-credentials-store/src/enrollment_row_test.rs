//! The enrolling person on the active enrollment row (`initiative/D135`): kept through
//! `credentials.sqlite`, absent from the stored JSON when no grant named one, and refused when
//! the stored value is not a canonical UUIDv7.

use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, EnrollmentMetadataQueryError, EnrollmentRowChange,
    EnrollmentRowCorruption, EnrollmentRowWrite, StoredEnrollmentRow, StoredEnrollmentRowMetadata,
};

const NOW_MS: i64 = 1_790_000_000_000;
const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
const ENROLLMENT: &str = "019a0000-0000-7000-8000-000000000002";
const OWNER: &str = "019a0000-0000-7000-8000-0000000000b7";

fn active(owner_person_id: Option<&str>) -> StoredEnrollmentRow {
    let mut sealed = vec![1];
    sealed.resize(30, 0);
    StoredEnrollmentRow::Active {
        generation: 1,
        organization_id: ORGANIZATION.into(),
        deployment: "https://signin.example/".into(),
        enrollment_id: ENROLLMENT.into(),
        owner_person_id: owner_person_id.map(|owner| owner.parse().expect("person")),
        sealed,
    }
}

/// A store holding `row`, and the stored metadata JSON.
async fn store_holding(row: StoredEnrollmentRow) -> (tempfile::TempDir, CredentialsStore, String) {
    let directory = tempfile::tempdir().expect("fixture root");
    let mut store = CredentialsStore::open(&directory.path().join(CREDENTIALS_DATABASE))
        .await
        .expect("store");
    let machine_id = store
        .load_or_create_machine_id(NOW_MS)
        .await
        .expect("machine identity");
    let written = store
        .write_enrollment_row(&machine_id, 0, NOW_MS, |_| {
            EnrollmentRowChange::<()>::Write(row)
        })
        .await
        .expect("write");
    assert_eq!(written, EnrollmentRowWrite::Applied);
    let json: String = sqlx::query_scalar("SELECT enrollment_json FROM machine_identity")
        .fetch_one(store.connection_mut().await.unwrap())
        .await
        .expect("stored JSON");
    (directory, store, json)
}

#[tokio::test]
async fn the_enrolling_person_is_kept_and_read_back_with_the_active_enrollment() {
    let (_directory, mut store, json) = store_holding(active(Some(OWNER))).await;
    assert!(
        json.contains(&format!(r#""ownerPersonId":"{OWNER}""#)),
        "{json}"
    );
    let (machine_id, metadata) = store
        .read_any_enrollment_metadata()
        .await
        .expect("read")
        .expect("enrolled");
    let StoredEnrollmentRowMetadata::Active {
        owner_person_id, ..
    } = metadata
    else {
        panic!("active enrollment: {metadata:?}");
    };
    assert_eq!(owner_person_id, Some(OWNER.parse().expect("person")));
    assert_eq!(
        store.read_enrollment_row(&machine_id).await.expect("row"),
        active(Some(OWNER))
    );
}

#[tokio::test]
async fn an_enrollment_no_grant_named_an_owner_for_stores_no_owner() {
    let (_directory, mut store, json) = store_holding(active(None)).await;
    assert!(!json.contains("ownerPersonId"), "{json}");
    let (_, metadata) = store
        .read_any_enrollment_metadata()
        .await
        .expect("read")
        .expect("enrolled");
    assert!(
        matches!(
            metadata,
            StoredEnrollmentRowMetadata::Active {
                owner_person_id: None,
                ..
            }
        ),
        "{metadata:?}"
    );
}

#[tokio::test]
async fn a_stored_owner_that_is_not_a_canonical_uuidv7_is_corrupt() {
    for invalid in [
        OWNER.to_uppercase(),
        "019a0000-0000-4000-8000-0000000000b7".to_owned(),
        "not-a-person".to_owned(),
    ] {
        let (_directory, mut store, json) = store_holding(active(Some(OWNER))).await;
        let damaged = json.replace(OWNER, &invalid);
        sqlx::query("UPDATE machine_identity SET enrollment_json = ?")
            .bind(&damaged)
            .execute(store.connection_mut().await.unwrap())
            .await
            .expect("damage the stored owner");
        let read = store.read_any_enrollment_metadata().await;
        assert!(
            matches!(
                read,
                Err(EnrollmentMetadataQueryError::Corrupt(
                    EnrollmentRowCorruption::OwnerPersonId
                ))
            ),
            "{invalid}: {read:?}"
        );
    }
}
