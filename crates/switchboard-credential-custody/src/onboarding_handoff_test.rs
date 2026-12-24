use super::*;
use crate::{
    CustodyAccountKey, CustodyStoreId, MemorySecretCustodyBackend, SecretCustodyBackend,
    sealed_envelope::encrypt,
};

fn identity() -> MachineHandoffSigningKey {
    MachineHandoffSigningKey::load_or_create(
        &MemorySecretCustodyBackend::default(),
        CustodyStoreId::generate(123).unwrap(),
    )
    .unwrap()
}

fn machine() -> MachineId {
    "018f0011-2233-7444-8555-66778899aabc".parse().unwrap()
}

fn ceremony(n: u8) -> CeremonyId {
    CeremonyId::new_v7(1, [n; 10])
}

#[test]
fn transcript_hkdf_and_aead_match_independent_v2_vector() {
    // Computed independently with big-endian Buffer fields, HMAC-SHA512
    // extract and first expand block, and Node AES-GCM (tag appended).
    let backend = MemorySecretCustodyBackend::default();
    let store = CustodyStoreId::parse_canonical("018f0011-2233-7444-8555-66778899aabb").unwrap();
    backend
        .put_secret(
            &CustodyAccountKey::machine_handoff_sign_key(store),
            &[7; 32],
        )
        .unwrap();
    let identity = MachineHandoffSigningKey::load_or_create(&backend, store).unwrap();
    assert_eq!(
        STANDARD.encode(identity.public_key_bytes()),
        concat!(
            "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",
            "A8bPN2JX1MQ=",
        )
    );
    assert_eq!(
        identity.kid(),
        "mldsa65-sha512-02efab89581c0e4a0b9839f2f67e6490"
    );
    let context = HandoffContext {
        ceremony_id: CeremonyId::try_from("018f0011-2233-7444-8555-66778899aabb".to_owned())
            .unwrap(),
        machine_id: machine(),
        harness: AccountHarnessKind::Claude,
        kid: identity.kid().to_owned(),
        method: OnboardingMethod::SetupToken,
        expires_at_ms: 1_700_000_000_000,
        ek: [17; 1184],
    };
    let ciphertext = [34; 1088];
    let aad = context.envelope_aad(&ciphertext).unwrap();
    let key = context.aead_key(&[51; 32], &ciphertext).unwrap();
    let sealed = encrypt(&key, [68; 12], &aad, b"vector").unwrap();
    let transcript = context.challenge_transcript().unwrap();
    assert_eq!(
        STANDARD.encode(&transcript),
        concat!(
            "c3dpdGNoYm9hcmQub25ib2FyZGluZy5jaGFsbGVuZ2UudjIAAgAAAC9NTC1LRU0tNzY4K01MLURTQS02NStIS0RGLVNIQTUx",
            "MitBRVMtMjU2LUdDTS12MgAAACQwMThmMDAxMS0yMjMzLTc0NDQtODU1NS02Njc3ODg5OWFhYmIAAAAkMDE4ZjAwMTEtMjIz",
            "My03NDQ0LTg1NTUtNjY3Nzg4OTlhYWJjAAAABmNsYXVkZQAAAC9tbGRzYTY1LXNoYTUxMi0wMmVmYWI4OTU4MWMwZTRhMGI5",
            "ODM5ZjJmNjdlNjQ5MAAAAAtzZXR1cF90b2tlbgAAAAgAAAGLz+VoAAAABKARERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "EREREQ==",
        )
    );
    let device = sign_device_code_challenge(
        &identity,
        context.ceremony_id,
        machine(),
        AccountHarnessKind::Claude,
        "https://example.invalid/device".into(),
        Zeroizing::new("CODE-1234".into()),
        context.expires_at_ms,
    )
    .unwrap();
    assert_eq!(
        STANDARD.encode(device_code_transcript(&device).unwrap().as_slice()),
        concat!(
            "c3dpdGNoYm9hcmQub25ib2FyZGluZy5kZXZpY2UtY29kZS52MgACAAAAJDAxOGYwMDExLTIyMzMtNzQ0NC04NTU1LTY2Nzc4",
            "ODk5YWFiYgAAACQwMThmMDAxMS0yMjMzLTc0NDQtODU1NS02Njc3ODg5OWFhYmMAAAAGY2xhdWRlAAAAL21sZHNhNjUtc2hh",
            "NTEyLTAyZWZhYjg5NTgxYzBlNGEwYjk4MzlmMmY2N2U2NDkwAAAAHmh0dHBzOi8vZXhhbXBsZS5pbnZhbGlkL2RldmljZQAA",
            "AAlDT0RFLTEyMzQAAAAIAAABi8/laAA=",
        )
    );
    let signature = identity.sign_challenge(&transcript).unwrap();
    crate::verify_ml_dsa_65_signature(identity.public_key_bytes(), &transcript, &signature)
        .unwrap();
    assert_eq!(
        STANDARD.encode(digest(&SHA512, &transcript)),
        "rWeEmCz0B0cq3YE2Oto89gricO4AmXbWCeX72DrGlF2pECjq+koVVMgD3iwcPNY3VtDkv6JlHyuEjWCXSgxrTw=="
    );
    assert_eq!(
        STANDARD.encode(context.key_info(&ciphertext).unwrap()),
        concat!(
            "c3dpdGNoYm9hcmQub25ib2FyZGluZy5hZWFkLWtleS52MgACAAAAL01MLUtFTS03NjgrTUwtRFNBLTY1K0hLREYtU0hBNTEy",
            "K0FFUy0yNTYtR0NNLXYyAAAAJDAxOGYwMDExLTIyMzMtNzQ0NC04NTU1LTY2Nzc4ODk5YWFiYgAAACQwMThmMDAxMS0yMjMz",
            "LTc0NDQtODU1NS02Njc3ODg5OWFhYmMAAAAGY2xhdWRlAAAEQCIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
        )
    );
    assert_eq!(
        STANDARD.encode(&aad),
        concat!(
            "c3dpdGNoYm9hcmQub25ib2FyZGluZy5lbnZlbG9wZS1hYWQudjIAAgAAAC9NTC1LRU0tNzY4K01MLURTQS02NStIS0RGLVNI",
            "QTUxMitBRVMtMjU2LUdDTS12MgAAACQwMThmMDAxMS0yMjMzLTc0NDQtODU1NS02Njc3ODg5OWFhYmIAAAAkMDE4ZjAwMTEt",
            "MjIzMy03NDQ0LTg1NTUtNjY3Nzg4OTlhYWJjAAAABmNsYXVkZQAAAC9tbGRzYTY1LXNoYTUxMi0wMmVmYWI4OTU4MWMwZTRh",
            "MGI5ODM5ZjJmNjdlNjQ5MAAAAAtzZXR1cF90b2tlbgAAAAgAAAGLz+VoAAAABKARERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "ERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERERER",
            "EREREREREQAABEAiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIi",
            "IiIiIiIiIiIiIiIiIiIiIiIiIg==",
        )
    );
    assert_eq!(
        STANDARD.encode(key.as_slice()),
        "wQYCqH7D1QPszhim2cuUD9oIozFUfdXus9kmIHer+cU="
    );
    assert_eq!(STANDARD.encode(sealed), "5SoSJ966sBEYcPxeINUEjTU2gFnBuA==");
}

#[test]
fn persistent_seed_identifies_the_machine_and_never_stores_ephemeral_keys() {
    let backend = MemorySecretCustodyBackend::default();
    let store = CustodyStoreId::generate(123).unwrap();
    let first = MachineHandoffSigningKey::load_or_create(&backend, store).unwrap();
    let second = MachineHandoffSigningKey::load_or_create(&backend, store).unwrap();
    assert_eq!(first.public_key_bytes(), second.public_key_bytes());
    let prefix = digest(&SHA512, first.public_key_bytes()).as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(first.kid(), format!("mldsa65-sha512-{prefix}"));
    let account = CustodyAccountKey::machine_handoff_sign_key(store);
    assert_eq!(backend.read_secret(&account).unwrap().unwrap().len(), 32);
    let mut opener = OnboardingEnvelopeOpener::new(&first);
    let secret = "π".repeat(MAX_ONBOARDING_SECRET_BYTES / 2);
    for (method, tag) in [
        (OnboardingMethod::DeviceCode, "device_code"),
        (OnboardingMethod::BrowserCodePaste, "browser_code_paste"),
        (OnboardingMethod::SetupToken, "setup_token"),
        (OnboardingMethod::NativeApiKey, "native_api_key"),
        (OnboardingMethod::CloudVaultLease, "cloud_vault_lease"),
    ] {
        assert_eq!(onboarding_method_tag(method), tag);
        let challenge = opener
            .begin_ceremony(
                ceremony(1),
                machine(),
                AccountHarnessKind::Claude,
                method,
                20,
                10,
            )
            .unwrap();
        let seal = |value: &str| {
            seal_onboarding_secret_for_challenge(second.public_key_bytes(), &challenge, value)
        };
        assert!(seal("").is_err());
        assert!(seal(&format!("{secret}x")).is_err());
        let envelope = seal(&secret).unwrap();
        let opened = opener.open_envelope(&envelope, 19).unwrap();
        assert_eq!(opened.expose_secret(), secret);
        assert_eq!(format!("{opened:?}"), "[redacted]");
        assert_eq!(
            opener.open_envelope(&envelope, 19).unwrap_err(),
            CustodyError::CeremonyNotFound
        );
    }
    assert_eq!(backend.account_count(), 1);
    backend.put_secret(&account, &[0; 31]).unwrap();
    assert!(matches!(
        MachineHandoffSigningKey::load_or_create(&backend, store),
        Err(CustodyError::InvalidKey)
    ));
}

fn flip(encoded: &mut String) {
    let mut bytes = STANDARD.decode(&*encoded).unwrap();
    bytes[0] ^= 1;
    *encoded = STANDARD.encode(bytes);
}

#[test]
fn every_signed_field_is_authenticated_before_sealing() {
    let key = identity();
    let foreign = identity();
    for index in 0..7 {
        let mut opener = OnboardingEnvelopeOpener::new(&key);
        let mut challenge = opener
            .begin_ceremony(
                ceremony(1),
                machine(),
                AccountHarnessKind::Claude,
                OnboardingMethod::SetupToken,
                10,
                0,
            )
            .unwrap();
        assert!(
            seal_onboarding_secret_for_challenge(foreign.public_key_bytes(), &challenge, "secret")
                .is_err()
        );
        let OnboardingChallenge::SealedMachineHandoff {
            ceremony_id,
            kid,
            method,
            expires_at_ms,
            algorithm,
            ephemeral_ml_kem_768_ek_b64,
            ml_dsa_65_signature_b64,
            ..
        } = &mut challenge
        else {
            panic!("expected signed challenge")
        };
        match index {
            0 => *ceremony_id = ceremony(2),
            1 => kid.push('x'),
            2 => *method = OnboardingMethod::DeviceCode,
            3 => *expires_at_ms += 1,
            4 => algorithm.push('x'),
            5 => flip(ephemeral_ml_kem_768_ek_b64),
            _ => flip(ml_dsa_65_signature_b64),
        }
        assert!(
            seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "secret")
                .is_err(),
            "{index}"
        );
    }
}

#[test]
fn errors_spend_only_the_addressed_ceremony() {
    let key = identity();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    let begin = |opener: &mut OnboardingEnvelopeOpener<'_>, n| {
        opener
            .begin_ceremony(
                ceremony(n),
                machine(),
                AccountHarnessKind::Claude,
                OnboardingMethod::SetupToken,
                10,
                0,
            )
            .unwrap()
    };
    begin(&mut opener, 2);
    for index in 0..10 {
        let challenge = begin(&mut opener, 1);
        let mut envelope =
            seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "secret")
                .unwrap();
        match index {
            0 => flip(&mut envelope.kem_ciphertext_b64),
            1 => flip(&mut envelope.nonce_b64),
            2 => flip(&mut envelope.aead_ciphertext_b64),
            3 => envelope.algorithm.clear(),
            4 => envelope.kem_ciphertext_b64.push(' '),
            5 => envelope.nonce_b64 = STANDARD.encode([0; 11]),
            6 => envelope.aead_ciphertext_b64 = STANDARD.encode([0; 16]),
            7 => {
                envelope.aead_ciphertext_b64 =
                    STANDARD.encode(vec![0; MAX_ONBOARDING_SECRET_BYTES + 17])
            }
            8 => {
                envelope.kem_ciphertext_b64.pop();
            }
            _ => {}
        }
        let error = opener
            .open_envelope(&envelope, if index == 9 { 10 } else { 9 })
            .unwrap_err();
        assert_eq!(
            error,
            match index {
                3 => CustodyError::UnsupportedAlgorithm,
                9 => CustodyError::CeremonyExpired,
                _ => CustodyError::InvalidEnvelope,
            }
        );
        assert_eq!(
            opener.open_envelope(&envelope, 9).unwrap_err(),
            CustodyError::CeremonyNotFound
        );
        assert_eq!(opener.pending_count(), 1);
    }
    assert!(opener.cancel_ceremony(ceremony(2)));
    assert!(!opener.cancel_ceremony(ceremony(2)));
}

#[test]
fn single_flight_purge_and_cancel_follow_caller_time() {
    let key = identity();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    let method = OnboardingMethod::NativeApiKey;
    opener
        .begin_ceremony(
            ceremony(1),
            machine(),
            AccountHarnessKind::Claude,
            method,
            5,
            0,
        )
        .unwrap();
    assert!(matches!(
        opener.begin_ceremony(
            ceremony(1),
            machine(),
            AccountHarnessKind::Claude,
            method,
            7,
            4
        ),
        Err(CustodyError::CeremonyAlreadyActive)
    ));
    assert_eq!(opener.purge_expired(4), 0);
    assert!(matches!(
        opener.begin_ceremony(
            ceremony(2),
            machine(),
            AccountHarnessKind::Claude,
            method,
            5,
            5
        ),
        Err(CustodyError::CeremonyExpired)
    ));
    assert_eq!(opener.pending_count(), 0);
    opener
        .begin_ceremony(
            ceremony(2),
            machine(),
            AccountHarnessKind::Claude,
            method,
            8,
            5,
        )
        .unwrap();
    opener
        .begin_ceremony(
            ceremony(3),
            machine(),
            AccountHarnessKind::Claude,
            method,
            9,
            5,
        )
        .unwrap();
    assert_eq!(opener.purge_expired(8), 1);
    assert!(opener.cancel_ceremony(ceremony(3)));
}

#[test]
fn wire_decoding_and_pending_memory_are_bounded() {
    for bad in ["AA", "AA== ", "AB==", "-_==", "AAA", "AA==="] {
        assert!(decode_bounded(bad, 4).is_err(), "{bad}");
    }
    let key = identity();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    let method = OnboardingMethod::SetupToken;
    for expiry in [-1, 0, MAX_SAFE_JS_INTEGER + 1] {
        assert!(matches!(
            opener.begin_ceremony(
                ceremony(1),
                machine(),
                AccountHarnessKind::Claude,
                method,
                expiry,
                -2
            ),
            Err(CustodyError::InvalidTimestamp)
        ));
    }
    for i in 0..64 {
        opener
            .begin_ceremony(
                ceremony(i),
                machine(),
                AccountHarnessKind::Claude,
                method,
                10,
                1,
            )
            .unwrap();
    }
    assert_eq!(opener.pending_count(), 64);
    assert!(matches!(
        opener.begin_ceremony(
            ceremony(64),
            machine(),
            AccountHarnessKind::Claude,
            method,
            20,
            9
        ),
        Err(CustodyError::CeremonyLimitReached)
    ));
    opener
        .begin_ceremony(
            ceremony(64),
            machine(),
            AccountHarnessKind::Claude,
            method,
            MAX_SAFE_JS_INTEGER,
            10,
        )
        .unwrap();
    assert_eq!(opener.pending_count(), 1);
}

#[test]
fn authenticated_non_utf8_and_cross_ceremony_payloads_are_consumed() {
    use aws_lc_rs::kem::EncapsulationKey;
    let key = identity();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    let method = OnboardingMethod::SetupToken;
    let challenge = opener
        .begin_ceremony(
            ceremony(1),
            machine(),
            AccountHarnessKind::Claude,
            method,
            10,
            0,
        )
        .unwrap();
    opener
        .begin_ceremony(
            ceremony(2),
            machine(),
            AccountHarnessKind::Claude,
            method,
            10,
            0,
        )
        .unwrap();
    let mut envelope =
        seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "token").unwrap();
    envelope.ceremony_id = ceremony(2);
    assert_eq!(
        opener.open_envelope(&envelope, 1).unwrap_err(),
        CustodyError::InvalidEnvelope
    );
    let context = &opener.pending[&ceremony(1)].context;
    let (ct, shared) = EncapsulationKey::new(&ML_KEM_768, &context.ek)
        .unwrap()
        .encapsulate()
        .unwrap();
    let aes = context.aead_key(shared.as_ref(), ct.as_ref()).unwrap();
    let body = encrypt(
        &aes,
        [9; 12],
        &context.envelope_aad(ct.as_ref()).unwrap(),
        &[0xff],
    )
    .unwrap();
    let invalid = SealedHandoffEnvelope {
        ceremony_id: ceremony(1),
        algorithm: ONBOARDING_ENVELOPE_ALGORITHM.to_owned(),
        kem_ciphertext_b64: STANDARD.encode(ct.as_ref()),
        nonce_b64: STANDARD.encode([9; 12]),
        aead_ciphertext_b64: STANDARD.encode(body),
    };
    assert_eq!(
        opener.open_envelope(&invalid, 1).unwrap_err(),
        CustodyError::InvalidSecret
    );
    assert_eq!(opener.pending_count(), 0);
}

#[test]
fn harness_tags_match_the_five_wire_names() {
    use AccountHarnessKind::{Antigravity, Claude, Codex, Cursor, GrokBuild};
    assert_eq!(
        [Codex, Claude, Antigravity, GrokBuild, Cursor].map(account_harness_tag),
        ["codex", "claude", "antigravity", "grok", "cursor"]
    );
}

#[test]
fn machine_and_harness_are_authenticated_before_sealing_and_when_opening() {
    const LEGACY: &str = "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v1";
    let key = identity();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    for field in ["machine", "harness", "legacy"] {
        let mut challenge = opener
            .begin_ceremony(
                ceremony(1),
                machine(),
                AccountHarnessKind::Claude,
                OnboardingMethod::SetupToken,
                10,
                0,
            )
            .unwrap();
        let mut envelope =
            seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "test")
                .unwrap();
        let OnboardingChallenge::SealedMachineHandoff {
            machine_id,
            harness,
            algorithm,
            ..
        } = &mut challenge
        else {
            panic!("expected handoff")
        };
        let context = &mut opener.pending.get_mut(&ceremony(1)).unwrap().context;
        match field {
            "machine" => {
                *machine_id = String::from(ceremony(3)).parse().unwrap();
                context.machine_id = machine_id.clone();
            }
            "harness" => {
                *harness = AccountHarnessKind::GrokBuild;
                context.harness = *harness;
            }
            _ => {
                *algorithm = LEGACY.into();
                envelope.algorithm = LEGACY.into();
            }
        }
        let seal_error =
            seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "test")
                .err()
                .unwrap();
        let open_error = opener.open_envelope(&envelope, 1).unwrap_err();
        if field == "legacy" {
            assert_eq!(seal_error, CustodyError::UnsupportedAlgorithm);
            assert_eq!(open_error, CustodyError::UnsupportedAlgorithm);
        } else {
            assert_eq!(seal_error, CustodyError::InvalidSignature);
            assert_eq!(open_error, CustodyError::InvalidEnvelope);
        }
    }
}

#[test]
fn signed_device_code_authenticates_every_display_and_routing_field() {
    let key = identity();
    let foreign = identity();
    for index in 0..8 {
        let mut challenge = sign_device_code_challenge(
            &key,
            ceremony(1),
            machine(),
            AccountHarnessKind::Claude,
            "https://example.invalid/device".into(),
            Zeroizing::new("CODE-1234".into()),
            10,
        )
        .unwrap();
        verify_device_code_challenge(key.public_key_bytes(), &challenge).unwrap();
        assert_eq!(
            verify_device_code_challenge(foreign.public_key_bytes(), &challenge),
            Err(CustodyError::InvalidSignature)
        );
        match index {
            0 => challenge.ceremony_id = ceremony(2),
            1 => challenge.machine_id = String::from(ceremony(3)).parse().unwrap(),
            2 => challenge.harness = AccountHarnessKind::GrokBuild,
            3 => challenge.kid.push('x'),
            4 => challenge.verification_uri.push('x'),
            5 => challenge.user_code.push('x'),
            6 => challenge.expires_at_ms += 1,
            _ => flip(&mut challenge.ml_dsa_65_signature_b64),
        }
        assert_eq!(
            verify_device_code_challenge(key.public_key_bytes(), &challenge),
            Err(CustodyError::InvalidSignature),
            "field {index}"
        );
    }
}
