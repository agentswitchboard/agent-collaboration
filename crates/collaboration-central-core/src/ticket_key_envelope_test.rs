use super::{
    ENVELOPE_V1_BYTES, EnvelopeAadInputs, EnvelopeCustodyError, KekDocument, KekDocumentError,
    KekId, KekRole, TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE, UnwrapBoundaryStage,
    build_envelope_v1_aad, encode_envelope_v1, parse_envelope_v1_with_trace,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fleet_runtime_ports::WrappedSeed;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
const ORG_ID: &str = "0195c1e0-0000-7000-8000-000000000010";
const KID: &str = "0195c1e0-0000-7000-8000-000000000020";

fn b64_32(byte: u8) -> String {
    URL_SAFE_NO_PAD.encode([byte; 32])
}

#[test]
fn kek_document_accepts_phase1_and_phase2_rotations_and_redacts_debug() {
    let phase1 = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"read"}}
        ]"#,
        b64_32(0x11),
        b64_32(0x22),
    );
    let doc1 = KekDocument::parse_json(&phase1).expect("phase 1 doc parses");
    assert_eq!(doc1.write_generation(), 1);
    assert_eq!(doc1.write_kek().kek_id().as_str(), KEK_ID_1);
    assert_eq!(doc1.write_kek().role(), KekRole::Write);
    assert!(doc1.get(&KekId::parse(KEK_ID_2).expect("id2")).is_some());

    let debug_text = format!("{doc1:?}");
    assert!(!debug_text.contains(&b64_32(0x11)));
    assert!(debug_text.contains("<redacted>"));

    let phase2 = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"read"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}
        ]"#,
        b64_32(0x11),
        b64_32(0x22),
    );
    let doc2 = KekDocument::parse_json(&phase2).expect("phase 2 doc parses");
    assert_eq!(doc2.write_generation(), 2);
    assert_eq!(doc2.write_kek().kek_id().as_str(), KEK_ID_2);
}

#[test]
fn kek_document_fails_closed_on_every_malformed_shape() {
    let key = b64_32(0x42);

    assert_eq!(
        KekDocument::parse_json("[]").unwrap_err(),
        KekDocumentError::EmptyDocument
    );
    assert_eq!(
        KekDocument::parse_json("not json").unwrap_err(),
        KekDocumentError::MalformedJson
    );
    // Unknown field rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{key}","role":"write","extra":1}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::MalformedJson
    );
    // Uppercase UUID rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{}","generation":1,"key_b64url":"{key}","role":"write"}}]"#,
            KEK_ID_1.to_uppercase()
        ))
        .unwrap_err(),
        KekDocumentError::InvalidKekId
    );
    // UUIDv4 rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"550e8400-e29b-41d4-a716-446655440000","generation":1,"key_b64url":"{key}","role":"write"}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::InvalidKekId
    );
    // Zero generation rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{KEK_ID_1}","generation":0,"key_b64url":"{key}","role":"write"}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::ZeroGeneration
    );
    // Duplicate kek_id rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[
                {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{key}","role":"read"}},
                {{"kek_id":"{KEK_ID_1}","generation":2,"key_b64url":"{key}","role":"write"}}
            ]"#
        ))
        .unwrap_err(),
        KekDocumentError::DuplicateKekId
    );
    // Non-increasing generation rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[
                {{"kek_id":"{KEK_ID_1}","generation":2,"key_b64url":"{key}","role":"read"}},
                {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{key}","role":"write"}}
            ]"#
        ))
        .unwrap_err(),
        KekDocumentError::NonIncreasingGeneration
    );
    // Zero write roles rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{key}","role":"read"}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::InvalidWriteRoleCount
    );
    // Two write roles rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[
                {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{key}","role":"write"}},
                {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{key}","role":"write"}}
            ]"#
        ))
        .unwrap_err(),
        KekDocumentError::InvalidWriteRoleCount
    );
    // Padded base64url rejected
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{key}=","role":"write"}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::InvalidKeyMaterial
    );
    // Short key rejected
    let short_key = URL_SAFE_NO_PAD.encode([0x42u8; 31]);
    assert_eq!(
        KekDocument::parse_json(&format!(
            r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{short_key}","role":"write"}}]"#
        ))
        .unwrap_err(),
        KekDocumentError::InvalidKeyMaterial
    );
}

#[test]
fn envelope_v1_header_checks_run_in_exact_order() {
    let kek_id = KekId::parse(KEK_ID_1).expect("kek_id");
    let wrapped = WrappedSeed::from_parts([0x60; 12], [0xaa; 48]);
    let envelope = encode_envelope_v1(&kek_id, &wrapped);
    assert_eq!(envelope.len(), ENVELOPE_V1_BYTES);

    let mut stages = Vec::new();
    let parsed = parse_envelope_v1_with_trace(&envelope, &mut |stage| stages.push(stage))
        .expect("valid envelope parses");
    assert_eq!(parsed.kek_id, kek_id);
    assert_eq!(parsed.wrapped_seed, wrapped);
    assert_eq!(
        stages,
        vec![
            UnwrapBoundaryStage::LengthChecked,
            UnwrapBoundaryStage::FixedHeaderChecked,
            UnwrapBoundaryStage::HeaderKekIdParsed,
        ]
    );

    // Wrong length stops before LengthChecked.
    stages.clear();
    assert_eq!(
        parse_envelope_v1_with_trace(&envelope[..98], &mut |s| stages.push(s)).unwrap_err(),
        EnvelopeCustodyError::SigningKeyTampered
    );
    assert!(stages.is_empty());

    // Wrong version byte stops after LengthChecked, before FixedHeaderChecked.
    for index in [0usize, 1, 2] {
        let mut bad = envelope;
        if let Some(byte) = bad.get_mut(index) {
            *byte ^= 0x02;
        }
        stages.clear();
        assert_eq!(
            parse_envelope_v1_with_trace(&bad, &mut |s| stages.push(s)).unwrap_err(),
            EnvelopeCustodyError::SigningKeyTampered
        );
        assert_eq!(stages, vec![UnwrapBoundaryStage::LengthChecked]);
    }

    // Uppercase kek_id in header stops after FixedHeaderChecked, before HeaderKekIdParsed.
    let mut upper = envelope;
    if let Some(slice) = upper.get_mut(3..39) {
        slice.copy_from_slice(KEK_ID_1.to_uppercase().as_bytes());
    }
    stages.clear();
    assert_eq!(
        parse_envelope_v1_with_trace(&upper, &mut |s| stages.push(s)).unwrap_err(),
        EnvelopeCustodyError::SigningKeyTampered
    );
    assert_eq!(
        stages,
        vec![
            UnwrapBoundaryStage::LengthChecked,
            UnwrapBoundaryStage::FixedHeaderChecked,
        ]
    );

    // AAD builder encodes exact length-prefixed fields.
    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: KEK_ID_1,
        organization_id: ORG_ID,
        kid: KID,
        algorithm: TICKET_KEY_ALGORITHM,
        key_purpose: TICKET_KEY_PURPOSE,
    });
    assert!(aad.starts_with(b"switchboard/central/ticket-signing-key-wrap\x01"));
}
