use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use switchboard_router_broker::{
    broker_transport::{ReleaseTrustError, load_release_authenticator},
    cdhash_manifest::{
        ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES, TEAM, TUI_CDHASH_MANIFEST_FILE,
        TUI_CDHASH_MANIFEST_SIG_FILE, key_id, signed_message,
    },
};

#[test]
fn installed_manifest_requires_the_pinned_signer_and_release_floor() {
    let dir = tempfile::tempdir().unwrap();
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[33; 32]).unwrap();
    let public: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES] = key.public_key().as_ref().try_into().unwrap();
    let wrong_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]> = vec![0; ML_DSA_65_PUBLIC_KEY_BYTES]
        .into_boxed_slice()
        .try_into()
        .unwrap();

    let install = |version: &str, algorithm: &str| {
        let raw = serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "releaseVersion": version,
            "teamId": TEAM,
            "targetTriple": "aarch64-apple-darwin",
            "entries": [{
                "binary": "agentstudio-daemon",
                "identifier": "dev.shravansunder.agentstudio-daemon",
                "sha512Hex": "aa".repeat(64),
                "cdhashHex": "bb".repeat(20)
            }]
        }))
        .unwrap();
        let mut bytes = vec![0_u8; ML_DSA_65_SIGNATURE_BYTES];
        let written = key.sign(&signed_message(&raw), &mut bytes).unwrap();
        assert_eq!(written, 3_309);
        let signature = serde_json::json!({
            "schemaVersion": 1,
            "algorithm": algorithm,
            "keyId": key_id(public),
            "signatureBase64": STANDARD.encode(bytes)
        });
        std::fs::write(dir.path().join(TUI_CDHASH_MANIFEST_FILE), raw).unwrap();
        std::fs::write(
            dir.path().join(TUI_CDHASH_MANIFEST_SIG_FILE),
            signature.to_string(),
        )
        .unwrap();
    };

    install("0.0.9", "ml-dsa-65");
    assert!(matches!(
        load_release_authenticator(dir.path(), Some(public)),
        Err(ReleaseTrustError::InvalidManifest)
    ));
    assert!(matches!(
        load_release_authenticator(dir.path(), Some(&wrong_key)),
        Err(ReleaseTrustError::InvalidManifest)
    ));

    install("0.1.0", "ml-dsa-65");
    assert!(load_release_authenticator(dir.path(), Some(public)).is_ok());
    assert!(matches!(
        load_release_authenticator(dir.path(), None),
        Err(ReleaseTrustError::UnprovisionedKey)
    ));
    assert!(matches!(
        load_release_authenticator(dir.path(), Some(&wrong_key)),
        Err(ReleaseTrustError::InvalidManifest)
    ));

    install("0.1.0", "ed25519");
    assert!(matches!(
        load_release_authenticator(dir.path(), Some(public)),
        Err(ReleaseTrustError::InvalidManifest)
    ));
}
