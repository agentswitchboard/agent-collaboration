use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use switchboard_router_broker::{
    broker_transport::{ReleaseTrustError, load_release_authenticator},
    cdhash_manifest::{TEAM, key_id, signed_message},
};
#[test]
fn installed_manifest_requires_the_pinned_signer_and_release_floor() {
    let dir = tempfile::tempdir().unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&[33; 32]).unwrap();
    let public: &[u8; 32] = key.public_key().as_ref().try_into().unwrap();
    for (version, valid) in [("0.0.9", false), ("0.1.0", true)] {
        let raw=serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"releaseVersion":version,"teamId":TEAM,"targetTriple":"aarch64-apple-darwin","entries":[{"binary":"agentstudio-daemon","identifier":"dev.shravansunder.agentstudio-daemon","sha256Hex":"aa".repeat(32),"cdhashHex":"bb".repeat(20)}]})).unwrap();
        let signature = serde_json::json!({"schemaVersion":1,"algorithm":"ed25519","keyId":key_id(public),"signatureBase64":STANDARD.encode(key.sign(&signed_message(&raw)).as_ref())});
        std::fs::write(dir.path().join("tui-cdhash-manifest.json"), raw).unwrap();
        std::fs::write(
            dir.path().join("tui-cdhash-manifest.sig.json"),
            signature.to_string(),
        )
        .unwrap();
        assert_eq!(
            load_release_authenticator(dir.path(), Some(public)).is_ok(),
            valid
        );
        assert!(matches!(
            load_release_authenticator(dir.path(), Some(&[0; 32])),
            Err(ReleaseTrustError::InvalidManifest)
        ));
    }
}
