use super::*;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
pub(crate) fn signed_fixture() -> (Vec<u8>, Vec<u8>, [u8; 32]) {
    let key = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
    let public = key.public_key().as_ref().try_into().unwrap();
    let raw = serde_json::to_vec(&ManifestFile {
        schema_version: 1,
        team_id: TEAM.into(),
        release_version: "0.1.0".into(),
        target_triple: "aarch64-apple-darwin".into(),
        entries: vec![ManifestEntry {
            binary: "agentstudio-gateway".into(),
            identifier: "dev.shravansunder.agentstudio-gateway".into(),
            sha256_hex: "12".repeat(32),
            cdhash_hex: "ab".repeat(20),
        }],
    })
    .unwrap();
    let sig = DetachedSignature {
        schema_version: 1,
        algorithm: "ed25519".into(),
        key_id: key_id(&public),
        signature_base64: STANDARD.encode(key.sign(&signed_message(&raw)).as_ref()),
    };
    (raw, serde_json::to_vec(&sig).unwrap(), public)
}
#[test]
fn authenticates_raw_bytes_and_enforces_floor() {
    let (mut raw, sig, public) = signed_fixture();
    let verified = CdhashManifest::verify(&raw, &sig, &public, MIN_TUI_RELEASE_VERSION).unwrap();
    assert_eq!(
        verified.pin("dev.shravansunder.agentstudio-gateway"),
        Some(&[0xab; 20])
    );
    assert!(
        CdhashManifest::verify(
            &raw,
            &sig,
            &public,
            ReleaseVersion {
                patch: 1,
                ..MIN_TUI_RELEASE_VERSION
            }
        )
        .is_err()
    );
    raw.push(b' ');
    assert!(CdhashManifest::verify(&raw, &sig, &public, MIN_TUI_RELEASE_VERSION).is_err());
}

#[test]
fn rejects_wrong_key_and_correctly_signed_wrong_team_or_schema() {
    let (raw, detached, public) = signed_fixture();
    assert!(CdhashManifest::verify(&raw, &detached, &[0; 32], MIN_TUI_RELEASE_VERSION).is_err());
    let signer = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
    for (old, new) in [
        (TEAM, "1111111111"),
        ("0.1.0", "0.0.9"),
        ("0.1.0", "0.01.0"),
        ("aarch64-apple-darwin", "wrong"),
        ("abab", "ABAB"),
        ("schemaVersion\":1", "schemaVersion\":2"),
        ("entries\":", "extra\":true,\"entries\":"),
    ] {
        let wrong = std::str::from_utf8(&raw).unwrap().replace(old, new);
        assert_ne!(wrong.as_bytes(), raw);
        let mut sig: DetachedSignature = serde_json::from_slice(&detached).unwrap();
        sig.signature_base64 =
            STANDARD.encode(signer.sign(&signed_message(wrong.as_bytes())).as_ref());
        let sig = serde_json::to_vec(&sig).unwrap();
        assert!(
            CdhashManifest::verify(wrong.as_bytes(), &sig, &public, MIN_TUI_RELEASE_VERSION)
                .is_err(),
            "{old}"
        );
    }
}
