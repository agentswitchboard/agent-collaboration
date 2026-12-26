use super::*;

#[test]
fn revision_covers_the_document_and_access_digest_covers_only_the_token() {
    let bytes =
        br#"{"auth_mode":"chatgpt","tokens":{"account_id":"one","access_token":"fixture"}}"#;
    let original = fingerprint_document(bytes).unwrap();
    let reformatted = fingerprint_document(&[bytes.as_slice(), b"\n"].concat()).unwrap();
    let revision: [u8; 64] = Sha512::digest(bytes).into();
    let access: [u8; 64] = Sha512::digest(b"fixture").into();
    assert!(*original.file_revision == revision);
    assert!(*original.access_digest == access);
    assert!(!original.same_revision(&reformatted));
    assert!(original.access_digest == reformatted.access_digest);
}

#[test]
fn api_key_document_requires_the_requested_key_without_oauth_or_key_disclosure() {
    let expected = "synthetic-key";
    let valid = br#"{"auth_mode":"apikey","OPENAI_API_KEY":"synthetic-key","tokens":null}"#;
    check_api_key_document(valid, Some(expected)).unwrap();
    for invalid in [
        r#"{"OPENAI_API_KEY":"old-key"}"#,
        r#"{"OPENAI_API_KEY":"synthetic-key","tokens":{}}"#,
        r#"{"OPENAI_API_KEY":"synthetic-key","auth_mode":"chatgpt"}"#,
        r#"{"OPENAI_API_KEY":"synthetic-key""#,
        r#"{"OPENAI_API_KEY":"synthetic-key","OPENAI_API_KEY":"synthetic-key"}"#,
    ] {
        let error = check_api_key_document(invalid.as_bytes(), Some(expected)).unwrap_err();
        let diagnostic = format!("{error} {error:?}");
        assert!(!diagnostic.contains(expected) && !diagnostic.contains("old-key"));
    }
}
