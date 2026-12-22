use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::path::Path;
use switchboard_router_broker::{
    broker_transport::{
        RELEASE_TUI_MANIFEST_VERIFYING_KEY, ReleaseTrustError, load_release_authenticator,
    },
    cdhash_manifest::{
        CdhashManifest, DetachedSignature, MANIFEST_SIGNATURE_ALGORITHM, MIN_TUI_RELEASE_VERSION,
        ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SEED_BYTES, ML_DSA_65_SIGNATURE_BYTES, ManifestFile,
        ReleaseVersion, TEAM, TUI_CDHASH_MANIFEST_FILE, TUI_CDHASH_MANIFEST_SIG_FILE, key_id,
        signed_message,
    },
};
use zeroize::Zeroizing;

#[test]
fn installed_manifest_requires_the_pinned_signer_and_release_floor() {
    let dir = super::broker_sessions::private_root();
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

const GOLDEN_MANIFEST: &[u8] = include_bytes!("../golden/tui-cdhash-manifest.json");
const GOLDEN_SIGNATURE: &[u8] = include_bytes!("../golden/tui-cdhash-manifest.sig.json");

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GoldenPublicKey {
    schema_version: u8,
    algorithm: String,
    key_id: String,
    public_key_bytes: usize,
    public_key_base64: String,
}

fn install_manifest(dir: &Path, manifest: &[u8], signature: &[u8]) {
    std::fs::write(dir.join(TUI_CDHASH_MANIFEST_FILE), manifest).unwrap();
    std::fs::write(dir.join(TUI_CDHASH_MANIFEST_SIG_FILE), signature).unwrap();
}

#[track_caller]
fn assert_invalid_manifest(dir: &Path, key: Option<&[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>) {
    assert!(matches!(
        load_release_authenticator(dir, key),
        Err(ReleaseTrustError::InvalidManifest)
    ));
}

#[test]
fn part_a_golden_cross_repo_vector_verifies_and_rejects_tampering() {
    let record: GoldenPublicKey = serde_json::from_slice(include_bytes!(
        "../golden/tui-cdhash-manifest-public-key.json"
    ))
    .unwrap();
    assert_eq!(record.schema_version, 1);
    assert_eq!(record.algorithm, "ml-dsa-65");
    assert_eq!(record.public_key_bytes, 1_952);
    let public: [u8; ML_DSA_65_PUBLIC_KEY_BYTES] = STANDARD
        .decode(record.public_key_base64)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(record.key_id, "11fdcbcb80ba4f97");
    assert_eq!(key_id(&public), record.key_id);

    let temp = super::broker_sessions::private_root();
    let dir = temp.path();
    install_manifest(dir, GOLDEN_MANIFEST, GOLDEN_SIGNATURE);
    assert!(load_release_authenticator(dir, Some(&public)).is_ok());
    let verified = CdhashManifest::verify(
        GOLDEN_MANIFEST,
        GOLDEN_SIGNATURE,
        &public,
        MIN_TUI_RELEASE_VERSION,
    )
    .unwrap();
    for (identifier, byte) in [
        ("dev.shravansunder.agentstudio-gateway", 0x11),
        ("dev.shravansunder.agentstudio-daemon", 0x22),
        ("dev.shravansunder.agstui-ui", 0x33),
        ("dev.shravansunder.agstui", 0x44),
    ] {
        assert_eq!(verified.pin(identifier), Some(&[byte; 20]), "{identifier}");
    }
    assert_invalid_manifest(dir, RELEASE_TUI_MANIFEST_VERIFYING_KEY);
    assert_invalid_manifest(dir, Some(&[0; ML_DSA_65_PUBLIC_KEY_BYTES]));

    // Change a hex digit in place so the manifest still parses and the CDHash is valid.
    let mut altered = GOLDEN_MANIFEST.to_vec();
    let first_pin = altered.windows(40).position(|w| w == [b'1'; 40]).unwrap();
    altered[first_pin] ^= 0x01;
    install_manifest(dir, &altered, GOLDEN_SIGNATURE);
    assert_invalid_manifest(dir, Some(&public));

    let mut signature: DetachedSignature = serde_json::from_slice(GOLDEN_SIGNATURE).unwrap();
    let mut bytes = STANDARD.decode(signature.signature_base64).unwrap();
    bytes[0] ^= 0x01;
    signature.signature_base64 = STANDARD.encode(bytes);
    install_manifest(
        dir,
        GOLDEN_MANIFEST,
        &serde_json::to_vec(&signature).unwrap(),
    );
    assert_invalid_manifest(dir, Some(&public));

    // Raise the floor independently of the signature to isolate version enforcement.
    let higher_floor = ReleaseVersion {
        major: 0,
        minor: 2,
        patch: 0,
    };
    assert!(
        CdhashManifest::verify(GOLDEN_MANIFEST, GOLDEN_SIGNATURE, &public, higher_floor).is_err()
    );
    let mut downgraded: ManifestFile = serde_json::from_slice(GOLDEN_MANIFEST).unwrap();
    assert_eq!(downgraded.release_version, "0.1.0");
    downgraded.release_version = "0.0.9".into();
    install_manifest(
        dir,
        &serde_json::to_vec(&downgraded).unwrap(),
        GOLDEN_SIGNATURE,
    );
    assert_invalid_manifest(dir, Some(&public));
}

#[test]
fn pinned_release_verifying_key_matches_key_id_and_fails_closed() {
    let Some(pinned) = RELEASE_TUI_MANIFEST_VERIFYING_KEY else {
        panic!("expected provisioned key")
    };
    assert_eq!(pinned.len(), ML_DSA_65_PUBLIC_KEY_BYTES);
    assert_eq!(pinned.len(), 1_952);
    assert_eq!(
        pinned[..8],
        [0x91, 0x03, 0x09, 0x7f, 0x26, 0x7c, 0x2a, 0x17]
    );
    assert_eq!(key_id(pinned), "f71d7ab80cb82f09");

    let temp = super::broker_sessions::private_root();
    let dir = temp.path();
    assert!(matches!(
        load_release_authenticator(dir, RELEASE_TUI_MANIFEST_VERIFYING_KEY),
        Err(ReleaseTrustError::MissingManifest)
    ));
    install_manifest(dir, GOLDEN_MANIFEST, GOLDEN_SIGNATURE);
    assert_invalid_manifest(dir, RELEASE_TUI_MANIFEST_VERIFYING_KEY);
    assert!(matches!(
        load_release_authenticator(dir, None),
        Err(ReleaseTrustError::UnprovisionedKey)
    ));

    let mut seed = Zeroizing::new([0_u8; ML_DSA_65_SEED_BYTES]);
    getrandom::fill(seed.as_mut()).unwrap();
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_ref()).unwrap();
    let public = signer.public_key().as_ref().try_into().unwrap();
    let mut bytes = vec![0; ML_DSA_65_SIGNATURE_BYTES];
    let written = signer
        .sign(&signed_message(GOLDEN_MANIFEST), &mut bytes)
        .unwrap();
    assert_eq!(written, ML_DSA_65_SIGNATURE_BYTES);
    let mut signature = DetachedSignature {
        schema_version: 1,
        algorithm: MANIFEST_SIGNATURE_ALGORITHM.into(),
        key_id: key_id(public),
        signature_base64: STANDARD.encode(bytes),
    };
    install_manifest(
        dir,
        GOLDEN_MANIFEST,
        &serde_json::to_vec(&signature).unwrap(),
    );
    assert!(load_release_authenticator(dir, Some(public)).is_ok());
    assert_invalid_manifest(dir, RELEASE_TUI_MANIFEST_VERIFYING_KEY);

    // Matching the release key ID alone must never authenticate another signer.
    signature.key_id = key_id(pinned);
    install_manifest(
        dir,
        GOLDEN_MANIFEST,
        &serde_json::to_vec(&signature).unwrap(),
    );
    assert_invalid_manifest(dir, RELEASE_TUI_MANIFEST_VERIFYING_KEY);
}
