//! Retained floor values and rows fail closed when they are malformed.
use super::{
    FloorRevision, OrganizationFloor, OrganizationFloorState, PersonFloor, PersonFloorState,
};
const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000c201";
const PERSON: &str = "019f0000-0000-7000-8000-00000000c202";
const SUBJECT: &str = "019f0000-0000-7000-8000-00000000c203";
// switchboard@b1c9f6f6: src/organizations/fleet-permission-policy-digest.ts
const POLICY: &str = "af40ec7fb999c4ef7f9611f322bab013e05666b56cd1d3101fac1e9e001d074a";
const NOW: i64 = 1_900_000_000_000;

fn organization_floor() -> OrganizationFloor {
    OrganizationFloor {
        revision: 3.try_into().unwrap(),
        state: OrganizationFloorState::Active,
        policy_digest: POLICY.into(),
        reject_through_ms: NOW - 10_000,
    }
}
fn person_floor() -> PersonFloor {
    PersonFloor {
        subject_id: SUBJECT.into(),
        revision: 4.try_into().unwrap(),
        state: PersonFloorState::Active,
    }
}

#[test]
fn corrupt_floor_domain_values_are_rejected() {
    for revision in [0, -1, 9_007_199_254_740_992] {
        assert!(FloorRevision::try_from(revision).is_err());
    }
    assert_eq!(
        FloorRevision::try_from(9_007_199_254_740_991)
            .unwrap()
            .get(),
        9_007_199_254_740_991
    );
    assert!(OrganizationFloorState::parse("paused").is_err());
    assert!(PersonFloorState::parse("gone").is_err());
}

#[test]
fn persisted_floor_rows_fail_closed_on_wrong_storage_types_and_pair_binding() {
    use central_storage::{ReadOutcome, SafeInteger, SqlValue};
    use fleet_signin::authorization_floor_store::{decode_organization_floor, decode_person_floor};
    let number = |value| SqlValue::Integer(SafeInteger::new(value).unwrap());
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let organization = ReadOutcome {
        columns: [
            "id",
            "minimum_revision",
            "state",
            "permission_policy_digest",
            "request_reject_through_ms",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        rows: vec![vec![
            text(ORGANIZATION),
            number(3),
            text("active"),
            text(POLICY),
            number(NOW - 10_000),
        ]],
    };
    assert_eq!(
        decode_organization_floor(&organization, ORGANIZATION).unwrap(),
        Some(organization_floor())
    );
    for (index, value) in [
        (0, text(PERSON)),
        (1, text("3")),
        (1, number(0)),
        (2, text("paused")),
        (3, text("")),
        (4, number(-1)),
        (4, text("0")),
    ] {
        let mut broken = organization.clone();
        *broken.rows.first_mut().unwrap().get_mut(index).unwrap() = value;
        assert!(decode_organization_floor(&broken, ORGANIZATION).is_err());
    }
    let person = ReadOutcome {
        columns: [
            "id",
            "organization_id",
            "person_id",
            "minimum_revision",
            "state",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        rows: vec![vec![
            text(SUBJECT),
            text(ORGANIZATION),
            text(PERSON),
            number(4),
            text("active"),
        ]],
    };
    assert_eq!(
        decode_person_floor(&person, ORGANIZATION, PERSON).unwrap(),
        Some(person_floor())
    );
    for (index, value) in [
        (0, text("019f0000-0000-4000-8000-00000000c203")),
        (1, text(PERSON)),
        (2, text(ORGANIZATION)),
        (3, text("4")),
        (3, number(0)),
        (4, text("gone")),
    ] {
        let mut broken = person.clone();
        *broken.rows.first_mut().unwrap().get_mut(index).unwrap() = value;
        assert!(decode_person_floor(&broken, ORGANIZATION, PERSON).is_err());
    }
    let mut duplicate = person.clone();
    duplicate.rows.extend(person.rows);
    assert!(decode_person_floor(&duplicate, ORGANIZATION, PERSON).is_err());
}
