use std::cell::Cell;

use hegel::generators as gs;
use serde_json::json;

use super::{decode_base64url, encode_base64url_for_test as encode, enrolling_person};
use crate::SecretValue;

const PERSON: &str = "019a3dce-2000-7000-8000-0000000000b7";

/// A token shaped as sign-in mints it: header, claims and signature segments.
fn token_with_claims(claims: &serde_json::Value) -> SecretValue {
    let header = encode(br#"{"alg":"EdDSA","typ":"JWT"}"#);
    let claims = encode(claims.to_string().as_bytes());
    SecretValue::new(format!("{header}.{claims}.c2lnbmF0dXJl")).expect("token")
}

fn token(text: &str) -> SecretValue {
    SecretValue::new(text.to_owned()).expect("token")
}

#[test]
fn a_token_whose_subject_is_a_uuidv7_names_that_person() {
    let named = enrolling_person(&token_with_claims(&json!({
        "sub": PERSON, "aud": "machine", "exp": 1_893_456_300,
    })));
    assert_eq!(named, Some(PERSON.parse().expect("person")));
}

#[test]
fn a_token_that_is_not_a_jwt_or_names_no_canonical_person_names_no_one() {
    let two_segments = format!(
        "{}.{}",
        encode(b"{}"),
        encode(json!({"sub": PERSON}).to_string().as_bytes())
    );
    let four_segments = format!("{two_segments}.sig.extra");
    for (case, access_token) in [
        ("opaque", token("opaque-access-token-not-jwt")),
        ("two segments", token(&two_segments)),
        ("four segments", token(&four_segments)),
        ("claims not base64url", token("aGVhZGVy.not base64!.c2ln")),
        ("claims not JSON", token(&format!("h.{}.s", encode(b"sub")))),
        ("no sub", token_with_claims(&json!({"aud": "machine"}))),
        ("sub not a string", token_with_claims(&json!({"sub": 7}))),
        (
            "uppercase sub",
            token_with_claims(&json!({"sub": PERSON.to_uppercase()})),
        ),
    ] {
        assert_eq!(enrolling_person(&access_token), None, "{case}");
    }
}

/// The rule over drawn identifiers: the token names the person exactly when its `sub` is a
/// canonical version 7, RFC 4122 variant UUID, and then names that identifier.
#[test]
fn generated_subjects_name_a_person_exactly_when_they_are_canonical_uuidv7() {
    let named = Cell::new(0_u32);
    let refused = Cell::new(0_u32);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let drawn: [u8; 16] = std::array::from_fn(|_| case.draw(gs::integers::<u8>()));
        // Exercise both outcomes for every draw, including the single
        // accepted combination, regardless of the generator's seed.
        for version in 1_u8..=8 {
            for rfc_variant in [false, true] {
                let mut bytes = drawn;
                bytes[6] = (bytes[6] & 0x0f) | (version << 4);
                bytes[8] = if rfc_variant {
                    (bytes[8] & 0x3f) | 0x80
                } else {
                    bytes[8] & 0x7f
                };
                let subject = uuid::Uuid::from_bytes(bytes).hyphenated().to_string();
                let result = enrolling_person(&token_with_claims(&json!({ "sub": subject })));
                if version == 7 && rfc_variant {
                    assert_eq!(result, Some(subject.parse().expect("canonical UUIDv7")));
                    named.set(named.get() + 1);
                } else {
                    assert_eq!(result, None, "{subject}");
                    refused.set(refused.get() + 1);
                }
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    assert!(named.get() > 0, "no drawn subject named a person");
    assert!(refused.get() > 0, "no drawn subject was refused");
}

/// RFC 4648 §10's vectors, in the URL-safe alphabet without padding.
#[test]
fn the_decoder_reads_the_rfc_4648_vectors() {
    for (encoded, plain) in [
        ("", ""),
        ("Zg", "f"),
        ("Zm8", "fo"),
        ("Zm9v", "foo"),
        ("Zm9vYg", "foob"),
        ("Zm9vYmE", "fooba"),
        ("Zm9vYmFy", "foobar"),
    ] {
        assert_eq!(
            decode_base64url(encoded).as_deref(),
            Some(plain.as_bytes()),
            "{encoded}"
        );
    }
    // The two characters base64url has instead of base64's '+' and '/'.
    assert_eq!(decode_base64url("-_8").as_deref(), Some(&[0xfb, 0xff][..]));
}

#[test]
fn the_decoder_refuses_what_no_unpadded_base64url_encoder_writes() {
    for (case, segment) in [
        ("padding", "Zg=="),
        ("standard alphabet", "+/8"),
        ("one character left over", "Zm9vY"),
        ("unused bits not zero", "Zh"),
        ("space", "Zm 9v"),
    ] {
        assert_eq!(decode_base64url(segment), None, "{case}");
    }
}

/// Every byte string round-trips through the test encoder and the decoder.
#[hegel::test(test_cases = 200)]
fn generated_bytes_round_trip_through_base64url(case: hegel::TestCase) {
    let length = case.draw(gs::integers::<usize>().max_value(64));
    let bytes: Vec<u8> = (0..length)
        .map(|_| case.draw(gs::integers::<u8>()))
        .collect();
    assert_eq!(decode_base64url(&encode(&bytes)), Some(bytes));
}
