use super::read_revision;
use sha2::Digest;

#[tokio::test]
async fn auth_revision_binds_file_and_token_separately_with_sha512() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("auth.json");
    let file = br#"{"tokens":{"account_id":"fixture","access_token":"abc"}}"#;
    std::fs::write(&path, file).unwrap();

    let actual = read_revision(&path).await.unwrap();

    assert_eq!(
        actual.revision,
        <[u8; 64]>::from(sha2::Sha512::digest(file))
    );
    assert_eq!(
        actual.access_digest,
        <[u8; 64]>::from(sha2::Sha512::digest(b"abc"))
    );
}
