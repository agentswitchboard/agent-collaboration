use std::cell::Cell;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hegel::generators as gs;
use serde_json::json;

use super::enrolling_person;
use crate::SecretValue;

const PERSON: &str = "019a3dce-2000-7000-8000-0000000000b7";

/// A token shaped as sign-in mints it: header, claims and signature segments.
fn token_with_claims(claims: &serde_json::Value) -> SecretValue {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(claims.to_string());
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
        URL_SAFE_NO_PAD.encode("{}"),
        URL_SAFE_NO_PAD.encode(json!({"sub": PERSON}).to_string())
    );
    let four_segments = format!("{two_segments}.sig.extra");
    for (case, access_token) in [
        ("opaque", token("opaque-access-token-not-jwt")),
        ("two segments", token(&two_segments)),
        ("four segments", token(&four_segments)),
        ("claims not base64url", token("aGVhZGVy.not base64!.c2ln")),
        (
            "claims not JSON",
            token(&format!("h.{}.s", URL_SAFE_NO_PAD.encode("sub"))),
        ),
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
        let mut bytes: [u8; 16] = std::array::from_fn(|_| case.draw(gs::integers::<u8>()));
        let version = case.draw(gs::integers::<u8>().min_value(1).max_value(8));
        let rfc_variant = case.draw(gs::booleans());
        bytes[6] = (bytes[6] & 0x0f) | (version << 4);
        bytes[8] = if rfc_variant {
            (bytes[8] & 0x3f) | 0x80
        } else {
            bytes[8] & 0x7f
        };
        let subject = uuid::Uuid::from_bytes(bytes).hyphenated().to_string();
        let result = enrolling_person(&token_with_claims(&json!({ "sub": subject })));
        if version == 7 && rfc_variant {
            named.set(named.get() + 1);
            assert_eq!(result, Some(subject.parse().expect("canonical UUIDv7")));
        } else {
            refused.set(refused.get() + 1);
            assert_eq!(result, None, "{subject}");
        }
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    assert!(named.get() > 0, "no drawn subject named a person");
    assert!(refused.get() > 0, "no drawn subject was refused");
}
