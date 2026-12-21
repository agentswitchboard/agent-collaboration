use super::{DpopKey, sha256_base64url};

#[test]
fn imports_a_p256_pkcs8_v1_document_and_preserves_oauth_hashes() {
    // Public fixture with scalar one and the P-256 generator as its public point.
    // The RFC 5208 document and both digests are independent of the signing library.
    let document = concat!(
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAGhRANCAARrF9Hy4SxCR_i85uVjpEDydwN9gS3r",
        "M6D0oTlF2JjClk_jQuL-Gn-bjufrSnwPnhYrzjNXazFezsu2QGg3v1H1"
    );
    let key = DpopKey::import(document).unwrap();
    assert_eq!(
        key.thumbprint().unwrap(),
        "xx0BcA-wMohw8atYDJOe6peGModklG2wRHBlXHMvl0M"
    );
    assert_eq!(
        sha256_base64url(b"test-token"),
        "TF3Jt3CJBfd_Xl0WMWtd-0JeaMsybc1VqGDpCncHAx4"
    );
}
