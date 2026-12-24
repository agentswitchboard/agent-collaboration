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
