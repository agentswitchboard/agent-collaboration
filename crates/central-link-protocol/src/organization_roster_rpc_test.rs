use super::{OrganizationRosterCursor, OrganizationRosterReply, OrganizationRosterRequest};
use serde_json::{Value, json};

const ID: &str = "019f0000-0000-7000-8000-00000000d299";
#[test]
fn private_roster_vectors_round_trip_exactly() {
    for raw in [
        r#"{"operation":"organizationExists","organizationId":"019f0000-0000-7000-8000-00000000d299"}"#,
        r#"{"operation":"listOrganizationIdsPage","cursor":null,"limit":25}"#,
        r#"{"operation":"listOrganizationIdsPage","cursor":"v1.019f0000-0000-7000-8000-00000000d299","limit":1}"#,
    ] {
        assert_eq!(
            serde_json::to_string(&serde_json::from_str::<OrganizationRosterRequest>(raw).unwrap())
                .unwrap(),
            raw
        );
    }
    for raw in [
        r#"{"result":"organizationExists","organizationId":"019f0000-0000-7000-8000-00000000d299","exists":true}"#,
        r#"{"result":"organizationIdsPage","organizationIds":[],"nextCursor":null}"#,
        r#"{"result":"organizationIdsPage","organizationIds":["019f0000-0000-7000-8000-00000000d299"],"nextCursor":"v1.019f0000-0000-7000-8000-00000000d299"}"#,
    ] {
        assert_eq!(
            serde_json::to_string(&serde_json::from_str::<OrganizationRosterReply>(raw).unwrap())
                .unwrap(),
            raw
        );
    }
}
#[test]
fn rejects_missing_fields_unknown_fields_and_out_of_domain_values() {
    let refused = |value: Value| {
        assert!(
            serde_json::from_value::<OrganizationRosterRequest>(value.clone()).is_err(),
            "{value}"
        )
    };
    let page = "listOrganizationIdsPage";
    refused(json!({"operation":page,"limit":1}));
    refused(json!({"operation":page,"limit":1,"cursor":null,"extra":true}));
    refused(json!({"operation":"organizationExists","organizationId":ID,"extra":true}));
    for limit in [
        json!(0),
        json!(26),
        json!(-1),
        json!(1.5),
        json!("1"),
        Value::Null,
    ] {
        refused(json!({"operation":page,"cursor":null,"limit":limit}));
    }
    for cursor in [String::new(), "x".repeat(513), "v1:abc".into(), "é".into()] {
        refused(json!({"operation":page,"cursor":cursor,"limit":1}));
    }
    for id in [ID.to_uppercase(), ID.replace("-7000-", "-4000-")] {
        refused(json!({"operation":"organizationExists","organizationId":id}));
    }
    assert!(OrganizationRosterCursor::try_from("a".repeat(512)).is_ok());
    assert!(OrganizationRosterCursor::try_from("Az09._~+/=-".to_owned()).is_ok());
}
