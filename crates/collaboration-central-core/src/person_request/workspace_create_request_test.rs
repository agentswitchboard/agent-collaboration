//! The create intent's canonical bytes and digest are the request log's replay key.
use super::CreateWorkspaceRequest;
use serde_json::json;

fn fixture_request() -> CreateWorkspaceRequest {
    serde_json::from_value(json!({
        "organizationId":"019a3dce-2000-7000-8000-000000000001",
        "operationId":"019a3dce-2000-7000-8000-000000000003",
        "name":"Fixture workspace",
        "description":"Fixture description"
    }))
    .unwrap()
}

#[test]
fn create_intent_keeps_its_canonical_bytes_and_digest() {
    // Arrange: the independent byte and digest oracle recorded for this request.
    let request = fixture_request();

    // Act
    let canonical = request.canonical_intent().unwrap();
    let digest = request.intent_digest().unwrap();

    // Assert
    assert_eq!(
        canonical,
        r#"{"operation":"CreateWorkspace","operationId":"019a3dce-2000-7000-8000-000000000003","organization":"019a3dce-2000-7000-8000-000000000001","params":{"description":"Fixture description","name":"Fixture workspace"},"target":"019a3dce-2000-7000-8000-000000000001","v":1}"#
    );
    assert_eq!(
        digest,
        "Ymh3YLCKAbwWrwGV8H0x4NbrxTKfwp-qNAi_gu4h3aUUTk1ZFroug-YePb8QQdbjx2i5B4LuLsEQgdLzKvMtHA"
    );
}

#[test]
fn a_changed_name_or_description_changes_the_digest() {
    let request = fixture_request();
    let mut renamed = fixture_request();
    renamed.name = "Other workspace".to_owned().try_into().unwrap();
    let mut described = fixture_request();
    described.description = "Other description".to_owned();

    let digest = request.intent_digest().unwrap();

    assert_ne!(renamed.intent_digest().unwrap(), digest);
    assert_ne!(described.intent_digest().unwrap(), digest);
}

#[test]
fn a_name_that_would_be_trimmed_is_refused_rather_than_rewritten() {
    let mut padded = serde_json::to_value(fixture_request()).unwrap();
    padded["name"] = json!(" Fixture workspace");

    assert!(serde_json::from_value::<CreateWorkspaceRequest>(padded).is_err());
}
