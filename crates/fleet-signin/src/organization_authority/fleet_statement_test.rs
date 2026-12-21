use super::{ConfiguredStatementRefusal as Refusal, StampTimeRefusal};
use crate::organization_authority::fleet_statement_test_support::{
    FOREIGN_ORGANIZATION, ORGANIZATION, claims, header, organization, signed_statement, verifier,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_contracts::StoredStatementRefusal;
use fleet_runtime_ports::SyncTime;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::sync::atomic::Ordering;

#[test]
fn compact_statement_matches_switchboard_sha512_vector() {
    let compact = "eyJraWQiOiJrIn0.eyJwdXJwb3NlIjoiZmxlZXQtb3JnYW5pemF0aW9uLXN0YW1wIiwidmVyc2lvbiI6MSwiaXNzIjoiaHR0cHM6Ly9pLnRlc3QiLCJhdWQiOiJodHRwczovL2EudGVzdCIsInN1YiI6IjExMTExMTExLTExMTEtNzExMS04MTExLTExMTExMTExMTExMSIsIm9yZ2FuaXphdGlvbl9pZCI6IjExMTExMTExLTExMTEtNzExMS04MTExLTExMTExMTExMTExMSIsImlhdCI6MSwiZXhwIjoyfQ.c2ln";
    let digest =
        crate::organization_authority::fleet_statement_wire::digest_compact_statement(compact);
    assert_eq!(
        digest.as_str(),
        "e0b72c7e969d5cc831b76c2ebdcecfb4ca115538275f914406d33f7de13b34b5d35355443d69de7adab738d52c140dd9140b6dc72831cc1f339f7316b7802a1c"
    );
}

#[tokio::test]
async fn legacy_predecessor_is_malformed_for_renewal_and_stored_facts() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["replaces"] = json!("a".repeat(64));
    let compact = signed_statement(&header(), &input);
    assert_eq!(
        verifier.verify(&compact).await.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::Malformed)
    );
    assert_eq!(
        verifier
            .verify_stored_statement_facts(&compact)
            .await
            .unwrap_err(),
        StoredStatementRefusal::Malformed
    );
}

#[tokio::test]
async fn fleet_statement_accepts_a_real_signature_with_the_exact_sign_in_profile() {
    let (verifier, _) = verifier();
    let statement = signed_statement(&header(), &claims());
    let verified = verifier.verify(&statement).await.unwrap();
    assert_eq!(verified.organization_id(), &organization(ORGANIZATION));
    assert_eq!(verified.key_id(), "019f0000-0000-7000-8000-00000000aa07");
    assert_eq!(verified.expires_at().0, 1_800_000_600);
    assert!(verified.replaces().is_none());
}

#[tokio::test]
async fn fleet_statement_refuses_a_forged_signature() {
    let (verifier, _) = verifier();
    let valid = signed_statement(&header(), &claims());
    let (signed, _) = valid.rsplit_once('.').unwrap();
    let forged = format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode([0; fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES])
    );
    assert_eq!(
        verifier.verify(&forged).await.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::BadSignature)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_an_edited_signed_predecessor() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["replaces"] = json!("ab".repeat(64));
    let original = signed_statement(&header(), &input);
    let (_, signature) = original.rsplit_once('.').unwrap();
    input["replaces"] = json!("cd".repeat(64));
    let edited = format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header()).unwrap()),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&input).unwrap()),
        signature
    );

    let result = verifier.verify(&edited).await;

    assert_eq!(
        result.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::BadSignature)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_a_person_token_header() {
    let (verifier, _) = verifier();
    let mut input = header();
    input["typ"] = json!("at+jwt");
    let statement = signed_statement(&input, &claims());
    assert_eq!(
        verifier.verify(&statement).await.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::WrongTokenType)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_another_signed_purpose() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["purpose"] = json!("person-token");
    let statement = signed_statement(&header(), &input);
    assert_eq!(
        verifier.verify(&statement).await.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::WrongPurpose)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_another_audience() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["aud"] = json!("https://another.example.invalid/identity");
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::WrongAudience)
    );
}

#[tokio::test]
async fn fleet_statement_expires_at_the_exact_exp_boundary() {
    let (verifier, clock) = verifier();
    let statement = signed_statement(&header(), &claims());
    clock.0.store(1_800_000_599_999, Ordering::SeqCst);
    assert!(verifier.verify(&statement).await.is_ok());
    clock.0.store(1_800_000_600_000, Ordering::SeqCst);
    assert_eq!(
        verifier.verify(&statement).await.unwrap_err(),
        Refusal::Time(StampTimeRefusal::Expired)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_another_organization_even_with_its_real_signature() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["organization_id"] = json!(FOREIGN_ORGANIZATION);
    input["sub"] = json!(FOREIGN_ORGANIZATION);
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::OrganizationMismatch)
    );
}

#[tokio::test]
async fn fleet_statement_requires_subject_and_organization_to_agree() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["sub"] = json!(FOREIGN_ORGANIZATION);
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::OrganizationMismatch)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_a_different_issuer() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["iss"] = json!("https://another.example.invalid");
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::WrongIssuer)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_an_unsupported_version() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["version"] = json!(2);
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::UnsupportedVersion)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_a_future_issuance_time() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["iat"] = json!(1_800_000_001);
    assert_eq!(
        verifier
            .verify(&signed_statement(&header(), &input))
            .await
            .unwrap_err(),
        Refusal::Time(StampTimeRefusal::NotYetValid)
    );
}

#[tokio::test]
async fn fleet_statement_refuses_another_signature_algorithm() {
    let (verifier, _) = verifier();
    let mut input = header();
    input["alg"] = json!("RS256");
    assert_eq!(
        verifier
            .verify(&signed_statement(&input, &claims()))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::UnsupportedAlgorithm)
    );
}

#[tokio::test]
async fn fleet_statement_keeps_a_valid_signed_predecessor_without_applying_policy() {
    let (verifier, _) = verifier();
    let mut input = claims();
    input["replaces"] = json!("ab".repeat(64));
    let verified = verifier
        .verify(&signed_statement(&header(), &input))
        .await
        .unwrap();
    assert_eq!(verified.replaces().unwrap().as_str(), "ab".repeat(64));
}

#[tokio::test]
async fn fleet_statement_refuses_null_malformed_or_unsigned_profile_fields() {
    let (verifier, _) = verifier();
    for (field, value) in [
        ("replaces", Value::Null),
        ("replaces", json!("AB".repeat(64))),
        ("sid", json!("person-session")),
        ("aud", json!(["https://central.example.invalid/identity"])),
        ("exp", json!(9_007_199_254_740_992_i64)),
        ("iat", json!(-1)),
    ] {
        let mut input = claims();
        input[field] = value;
        assert_eq!(
            verifier
                .verify(&signed_statement(&header(), &input))
                .await
                .unwrap_err(),
            Refusal::Profile(StoredStatementRefusal::Malformed)
        );
    }
    let mut input = header();
    input["crit"] = json!(["future"]);
    assert_eq!(
        verifier
            .verify(&signed_statement(&input, &claims()))
            .await
            .unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::Malformed)
    );
}

#[tokio::test]
async fn stored_facts_keep_expired_bounds_without_changing_normal_verification() {
    // Arrange: the same real signature is read at and after its signed expiry.
    let (verifier, clock) = verifier();
    let statement = signed_statement(&header(), &claims());
    for now in [1_800_000_600_000, 1_800_000_601_000] {
        clock.0.store(now, Ordering::SeqCst);

        // Act: facts verification shares the real signature/profile verifier.
        let facts = verifier
            .verify_stored_statement_facts(&statement)
            .await
            .unwrap();

        // Assert: the factual result grants no current validity to any caller.
        assert_eq!(facts.key_id(), "019f0000-0000-7000-8000-00000000aa07");
        assert_eq!(facts.expires_at().0, 1_800_000_600);
        assert!(facts.digest().as_str() == format!("{:x}", Sha512::digest(statement.as_bytes())));
        assert_eq!(
            verifier.verify(&statement).await.unwrap_err(),
            Refusal::Time(StampTimeRefusal::Expired)
        );
    }
}

#[tokio::test]
async fn stored_facts_keep_future_issuance_without_changing_normal_verification() {
    // Arrange: a valid signature whose issuance is after the injected clock.
    let (verifier, _) = verifier();
    let mut input = claims();
    input["iat"] = json!(1_800_000_001);
    let statement = signed_statement(&header(), &input);

    // Act / Assert: rollback does not hide facts or authorize a future stamp.
    let facts = verifier
        .verify_stored_statement_facts(&statement)
        .await
        .unwrap();
    assert_eq!(facts.key_id(), "019f0000-0000-7000-8000-00000000aa07");
    assert_eq!(facts.expires_at().0, 1_800_000_600);
    assert!(facts.digest().as_str() == format!("{:x}", Sha512::digest(statement.as_bytes())));
    assert_eq!(
        verifier.verify(&statement).await.unwrap_err(),
        Refusal::Time(StampTimeRefusal::NotYetValid)
    );
}

#[tokio::test]
async fn stored_facts_and_normal_verification_share_signature_and_profile_refusals() {
    let (verifier, _) = verifier();
    let valid = signed_statement(&header(), &claims());
    let (signed, _) = valid.rsplit_once('.').unwrap();
    let forged = format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode([0; fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES])
    );
    assert_eq!(
        Refusal::from(
            verifier
                .verify_stored_statement_facts(&forged)
                .await
                .unwrap_err()
        ),
        Refusal::Profile(StoredStatementRefusal::BadSignature)
    );
    assert_eq!(
        verifier.verify(&forged).await.unwrap_err(),
        Refusal::Profile(StoredStatementRefusal::BadSignature)
    );

    // Every expected refusal is independent of current-time admission.
    for (field, value, expected) in [
        (
            "purpose",
            json!("person-token"),
            Refusal::Profile(StoredStatementRefusal::WrongPurpose),
        ),
        (
            "version",
            json!(2),
            Refusal::Profile(StoredStatementRefusal::UnsupportedVersion),
        ),
        (
            "iss",
            json!("https://another.example.invalid"),
            Refusal::Profile(StoredStatementRefusal::WrongIssuer),
        ),
        (
            "aud",
            json!("https://another.example.invalid/identity"),
            Refusal::Profile(StoredStatementRefusal::WrongAudience),
        ),
        (
            "organization_id",
            json!(FOREIGN_ORGANIZATION),
            Refusal::Profile(StoredStatementRefusal::OrganizationMismatch),
        ),
        (
            "sub",
            json!(FOREIGN_ORGANIZATION),
            Refusal::Profile(StoredStatementRefusal::OrganizationMismatch),
        ),
        (
            "exp",
            json!(1_799_999_900),
            Refusal::Profile(StoredStatementRefusal::Malformed),
        ),
        (
            "exp",
            json!(1_799_999_900 + super::MAXIMUM_STATEMENT_LIFETIME_SECONDS + 1),
            Refusal::Profile(StoredStatementRefusal::LifetimeExceedsPolicy),
        ),
        (
            "iat",
            json!(-1),
            Refusal::Profile(StoredStatementRefusal::Malformed),
        ),
    ] {
        let mut input = claims();
        input[field] = value;
        let statement = signed_statement(&header(), &input);
        assert_eq!(
            Refusal::from(
                verifier
                    .verify_stored_statement_facts(&statement)
                    .await
                    .unwrap_err()
            ),
            expected
        );
        assert_eq!(verifier.verify(&statement).await.unwrap_err(), expected);
    }
    for (field, value, expected) in [
        (
            "typ",
            json!("at+jwt"),
            Refusal::Profile(StoredStatementRefusal::WrongTokenType),
        ),
        (
            "alg",
            json!("RS256"),
            Refusal::Profile(StoredStatementRefusal::UnsupportedAlgorithm),
        ),
        (
            "kid",
            json!(""),
            Refusal::Profile(StoredStatementRefusal::Malformed),
        ),
        (
            "crit",
            json!(["future"]),
            Refusal::Profile(StoredStatementRefusal::Malformed),
        ),
    ] {
        let mut input = header();
        input[field] = value;
        let statement = signed_statement(&input, &claims());
        assert_eq!(
            Refusal::from(
                verifier
                    .verify_stored_statement_facts(&statement)
                    .await
                    .unwrap_err()
            ),
            expected
        );
        assert_eq!(verifier.verify(&statement).await.unwrap_err(), expected);
    }
}

#[tokio::test]
async fn applying_time_recheck_has_only_temporal_refusals() {
    let (verifier, _) = verifier();
    let compact = signed_statement(&header(), &claims());
    let verified = verifier.verify(&compact).await.unwrap();
    let sample = |millis| -> Result<(), StampTimeRefusal> {
        verified.require_valid_at(SyncTime::from_unix_millis(millis))
    };
    let issued_ms = verified.issued_at().0 * 1_000;
    let expires_ms = verified.expires_at().0 * 1_000;
    assert_eq!(sample(issued_ms - 1), Err(StampTimeRefusal::NotYetValid));
    assert_eq!(sample(issued_ms), Ok(()));
    assert_eq!(sample(expires_ms - 1), Ok(()));
    assert_eq!(sample(expires_ms), Err(StampTimeRefusal::Expired));
}

#[tokio::test]
async fn stamp_size_and_protected_header_are_checked_before_fetch() {
    use crate::issuer_test_support::issuer_signature;
    use crate::organization_authority::fleet_statement_test_support::{
        counted_verifier, signing_key,
    };
    use fleet_contracts::OrganizationStatement;
    let fetches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (verifier, _) = counted_verifier(fetches.clone());
    for (field, value, reason) in [
        ("alg", "EdDSA", StoredStatementRefusal::UnsupportedAlgorithm),
        ("kid", "legacy", StoredStatementRefusal::Malformed),
    ] {
        let mut invalid = header();
        invalid[field] = json!(value);
        assert_eq!(
            verifier
                .verify(&signed_statement(&invalid, &claims()))
                .await
                .unwrap_err(),
            Refusal::Profile(reason)
        );
    }

    // Pad the JSON with legal whitespace so the signature covers the exact limit.
    let mut head = header().to_string();
    while !head.len().is_multiple_of(3) {
        head.push(' ');
    }
    let encoded = URL_SAFE_NO_PAD.encode(head);
    let mut body = claims().to_string();
    body.extend(std::iter::repeat_n(
        ' ',
        (8192 - 4412 - 2 - encoded.len()) * 3 / 4 - body.len(),
    ));
    let input = format!("{encoded}.{}", URL_SAFE_NO_PAD.encode(body));
    let signature = URL_SAFE_NO_PAD.encode(issuer_signature(&signing_key(), &input));
    let compact = format!("{input}.{signature}");
    assert_eq!(compact.len(), 8192);
    let oversized = format!("{compact}A");
    assert!(OrganizationStatement::try_from(oversized.clone()).is_err());
    assert!(OrganizationStatement::try_from(compact.clone()).is_ok());
    for malformed in [oversized, format!("{input}.AB"), format!("{input}.AA==")] {
        assert!(matches!(
            super::ParsedFleetStatement::parse(&malformed),
            Err(StoredStatementRefusal::Malformed)
        ));
    }
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert!(verifier.verify(&compact).await.is_ok());
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
}
