use serde::Deserialize;

use super::{ApprovalDecideRequest, ApprovalListRequest};

#[derive(Deserialize)]
struct DecideIntentVector {
    body: ApprovalDecideRequest,
    canonical: String,
    digest: String,
}

#[test]
fn decide_intent_matches_the_retained_canonical_bytes() {
    let vectors: [DecideIntentVector; 3] =
        serde_json::from_str(include_str!("approval-decide-intent-vectors.json")).unwrap();
    for vector in vectors {
        assert_eq!(vector.body.canonical_intent().unwrap(), vector.canonical);
        assert_eq!(vector.body.intent_digest().unwrap(), vector.digest);
    }
}

#[test]
fn approval_list_input_requires_a_named_map() {
    assert!(
        serde_json::from_str::<ApprovalListRequest>(
            r#"["019a3dce-2000-7000-8000-000000000001","waiting",null]"#,
        )
        .is_err()
    );
}

#[test]
fn approval_list_defaults_only_an_omitted_limit() {
    use serde_json::{from_value, json, to_value};
    let mut body =
        json!({"organization":"019a3dce-2000-7000-8000-000000000001","filter":"waiting"});
    let request = from_value::<ApprovalListRequest>(body.clone()).unwrap();
    assert_eq!(u16::from(request.limit), 50);
    body["limit"] = json!(50);
    assert_eq!(to_value(request).unwrap(), body);
    for limit in [1, 100] {
        body["limit"] = json!(limit);
        let request = from_value::<ApprovalListRequest>(body.clone()).unwrap();
        assert_eq!(u16::from(request.limit), limit);
    }
    body["extra"] = json!(false);
    assert!(from_value::<ApprovalListRequest>(body.clone()).is_err());
    body.as_object_mut().unwrap().remove("extra");
    for limit in [json!(0), json!(101), json!(null)] {
        body["limit"] = limit;
        assert!(from_value::<ApprovalListRequest>(body.clone()).is_err());
    }
}
