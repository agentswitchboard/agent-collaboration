use super::*;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use serde_json::json;

type FixturePublicKey = Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>;

fn fixture_manifest() -> ManifestFile {
    ManifestFile {
        schema_version: 1,
        team_id: TEAM.into(),
        release_version: "0.1.0".into(),
        target_triple: "aarch64-apple-darwin".into(),
        entries: vec![ManifestEntry {
            binary: "agentstudio-gateway".into(),
            identifier: "dev.shravansunder.agentstudio-gateway".into(),
            sha512_hex: "12".repeat(64),
            cdhash_hex: "ab".repeat(20),
        }],
    }
}

fn sign_manifest(raw: &[u8], signer: &PqdsaKeyPair) -> (DetachedSignature, FixturePublicKey) {
    let public: FixturePublicKey = Box::<[u8]>::from(signer.public_key().as_ref())
        .try_into()
        .unwrap();
    let mut bytes = vec![0_u8; ML_DSA_65_SIGNATURE_BYTES];
    let written = signer.sign(&signed_message(raw), &mut bytes).unwrap();
    assert_eq!(written, 3_309);
    let signature = DetachedSignature {
        schema_version: 1,
        algorithm: MANIFEST_SIGNATURE_ALGORITHM.into(),
        key_id: key_id(&public),
        signature_base64: STANDARD.encode(bytes),
    };
    (signature, public)
}

pub(crate) fn signed_fixture() -> (Vec<u8>, Vec<u8>, FixturePublicKey) {
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[17; 32]).unwrap();
    let raw = serde_json::to_vec(&fixture_manifest()).unwrap();
    let (signature, public) = sign_manifest(&raw, &signer);
    (raw, serde_json::to_vec(&signature).unwrap(), public)
}

#[test]
fn verifies_the_tui_wire_format_and_returns_the_signed_pin() {
    let (raw, detached, public) = signed_fixture();
    let signature: DetachedSignature = serde_json::from_slice(&detached).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&raw).unwrap();

    assert_eq!(TUI_CDHASH_MANIFEST_FILE, "tui-cdhash-manifest.json");
    assert_eq!(TUI_CDHASH_MANIFEST_SIG_FILE, "tui-cdhash-manifest.sig.json");
    assert_eq!(
        signed_message(&raw),
        [b"switchboard-tui-cdhash-manifest-v1\0".as_slice(), &raw].concat()
    );
    assert_eq!(public.len(), 1_952);
    assert_eq!(signature.algorithm, "ml-dsa-65");
    assert_eq!(
        STANDARD.decode(signature.signature_base64).unwrap().len(),
        3_309
    );
    let hash = digest(&aws_lc_rs::digest::SHA512, public.as_slice());
    let prefix = u64::from_be_bytes(hash.as_ref()[..8].try_into().unwrap());
    assert_eq!(signature.key_id, format!("{prefix:016x}"));
    assert_eq!(manifest["entries"][0]["sha512Hex"], "12".repeat(64));

    let verified =
        CdhashManifest::verify(&raw, &detached, &public, MIN_TUI_RELEASE_VERSION).unwrap();
    assert_eq!(
        verified.pin("dev.shravansunder.agentstudio-gateway"),
        Some(&[0xab; 20])
    );
}

#[test]
fn authenticates_raw_bytes_and_enforces_floor() {
    let (mut raw, sig, public) = signed_fixture();
    let higher_floor = ReleaseVersion {
        patch: 1,
        ..MIN_TUI_RELEASE_VERSION
    };
    assert!(CdhashManifest::verify(&raw, &sig, &public, higher_floor).is_err());
    raw.push(b' ');
    assert!(CdhashManifest::verify(&raw, &sig, &public, MIN_TUI_RELEASE_VERSION).is_err());
}

#[test]
fn rejects_invalid_metadata_on_an_otherwise_valid_signature() {
    let (raw, detached, public) = signed_fixture();
    for (field, value) in [
        ("schemaVersion", json!(2)),
        ("algorithm", json!("ed25519")),
        ("algorithm", json!("ed25519ph")),
        ("algorithm", json!("ml-dsa-44")),
        ("keyId", json!("0000000000000000")),
    ] {
        let mut invalid: serde_json::Value = serde_json::from_slice(&detached).unwrap();
        assert_ne!(invalid[field], value);
        invalid[field] = value;
        let altered = serde_json::to_vec(&invalid).unwrap();
        assert!(
            CdhashManifest::verify(&raw, &altered, &public, MIN_TUI_RELEASE_VERSION).is_err(),
            "accepted {field} = {}",
            invalid[field]
        );
    }
}

#[test]
fn rejects_malformed_or_altered_signatures() {
    let (raw, detached, public) = signed_fixture();
    let mut signature: DetachedSignature = serde_json::from_slice(&detached).unwrap();
    let mut bytes = STANDARD.decode(&signature.signature_base64).unwrap();
    let shortened = STANDARD.encode(&bytes[..3_308]);
    let mut extended = bytes.clone();
    extended.push(0);
    bytes[0] ^= 1;
    for (case, invalid) in [
        ("short", shortened),
        ("long", STANDARD.encode(extended)),
        ("bit flip", STANDARD.encode(bytes)),
        ("invalid base64", "!!".into()),
    ] {
        signature.signature_base64 = invalid;
        let altered = serde_json::to_vec(&signature).unwrap();
        assert!(
            CdhashManifest::verify(&raw, &altered, &public, MIN_TUI_RELEASE_VERSION).is_err(),
            "{case}"
        );
    }
}

#[test]
fn rejects_another_signer_even_with_the_pinned_key_id() {
    let (raw, _, public) = signed_fixture();
    let other = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[18; 32]).unwrap();
    let (mut signature, other_public) = sign_manifest(&raw, &other);
    let valid = serde_json::to_vec(&signature).unwrap();
    assert!(CdhashManifest::verify(&raw, &valid, &other_public, MIN_TUI_RELEASE_VERSION).is_ok());

    signature.key_id = key_id(&public);
    let altered = serde_json::to_vec(&signature).unwrap();
    assert!(CdhashManifest::verify(&raw, &altered, &public, MIN_TUI_RELEASE_VERSION).is_err());
}

#[test]
fn rejects_wrong_key_and_correctly_signed_wrong_team_or_schema() {
    let (raw, detached, _) = signed_fixture();
    let wrong_key: FixturePublicKey = vec![0; ML_DSA_65_PUBLIC_KEY_BYTES]
        .into_boxed_slice()
        .try_into()
        .unwrap();
    assert!(CdhashManifest::verify(&raw, &detached, &wrong_key, MIN_TUI_RELEASE_VERSION).is_err());

    let manifest = serde_json::to_value(fixture_manifest()).unwrap();
    let entry = &manifest["entries"][0];
    for (field, value) in [
        ("teamId", json!("1111111111")),
        ("releaseVersion", json!("0.0.9")),
        ("releaseVersion", json!("0.01.0")),
        ("targetTriple", json!("x86_64-apple-darwin")),
        ("schemaVersion", json!(2)),
        ("extra", json!(true)),
        ("entries", json!([])),
        ("entries", json!([entry, entry])),
    ] {
        let mut invalid = manifest.clone();
        invalid[field] = value;
        assert_signed_manifest_rejected(&invalid);
    }
}

#[test]
fn rejects_correctly_signed_entries_with_invalid_hashes() {
    for (field, value) in [
        ("cdhashHex", "AB".repeat(20)),
        ("cdhashHex", "ab".repeat(19)),
        ("sha512Hex", "12".repeat(32)),
        ("sha512Hex", "12".repeat(63)),
        ("sha512Hex", "12".repeat(65)),
        ("sha512Hex", "AB".repeat(64)),
    ] {
        let mut invalid = serde_json::to_value(fixture_manifest()).unwrap();
        invalid["entries"][0][field] = json!(value);
        assert_signed_manifest_rejected(&invalid);
    }
}

fn assert_signed_manifest_rejected(manifest: &serde_json::Value) {
    // A valid signature lets the malformed document reach manifest validation.
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[17; 32]).unwrap();
    let raw = serde_json::to_vec(manifest).unwrap();
    let (signature, public) = sign_manifest(&raw, &signer);
    let detached = serde_json::to_vec(&signature).unwrap();
    for floor in [MIN_TUI_RELEASE_VERSION, "0.0.0".parse().unwrap()] {
        assert!(
            CdhashManifest::verify(&raw, &detached, &public, floor).is_err(),
            "accepted {manifest} with floor {floor:?}"
        );
    }
}
