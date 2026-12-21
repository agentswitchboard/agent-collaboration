//! `pq-cryptography/V8`: known answers, single-bit tampering in every region, claim checks
//! after the tag, rotation, and a generated round trip over owners and times.

use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

const MACHINE: &str = "019f0000-0000-7000-8000-000000000005";
const OTHER_MACHINE: &str = "019f0000-0000-7000-8000-000000000015";
const OWNER: &str = "019f0000-0000-7000-8000-000000000004";
const PROOF_ID: &str = "019f0000-0000-7000-8000-000000000006";
const OWNER_UID: u32 = 501;
const ISSUED_AT_MS: u64 = 1_800_000_000_000;

fn fixed_key() -> [u8; LOCAL_OWNER_PROOF_KEY_BYTES] {
    std::array::from_fn(|index| u8::try_from(index).unwrap())
}

fn machine() -> MachineId {
    MACHINE.parse().unwrap()
}

fn owner() -> PersonId {
    OWNER.parse().unwrap()
}

fn fixed_claims() -> ProofClaims {
    ProofClaims {
        version: PAYLOAD_VERSION,
        machine_id: id_bytes(MACHINE),
        os_uid: OWNER_UID,
        enrolled_owner_person_id: id_bytes(OWNER),
        issued_at_ms: ISSUED_AT_MS,
        expires_at_ms: ISSUED_AT_MS + LOCAL_OWNER_PROOF_TTL_MS,
        proof_id: id_bytes(PROOF_ID),
    }
}

fn fixed_authority() -> LocalOwnerProofAuthority {
    LocalOwnerProofAuthority::with_key(OWNER_UID, Zeroizing::new(fixed_key()))
}

/// The payload written field by field from the transcript, not by the code under test.
fn transcript_payload() -> Vec<u8> {
    let mut payload = vec![0x01];
    payload.extend(Uuid::parse_str(MACHINE).unwrap().as_bytes());
    payload.extend(OWNER_UID.to_be_bytes());
    payload.extend(Uuid::parse_str(OWNER).unwrap().as_bytes());
    payload.extend(ISSUED_AT_MS.to_be_bytes());
    payload.extend((ISSUED_AT_MS + 60_000).to_be_bytes());
    payload.extend(Uuid::parse_str(PROOF_ID).unwrap().as_bytes());
    payload
}

/// The pinned token for the fixed key and claims. A second implementation must produce these
/// 184 characters.
const KNOWN_TOKEN: &str = concat!(
    "lop1.",
    "AQGfAAAAAHAAgAAAAAAAAAUAAAH1AZ8AAAAAcACAAAAAAAAABAAAAaMYXFAAAAABoxhdOmABnwAAAABwAIAAAAAAAAAG",
    ".",
    "Q_KXreA2bwrt1BkvbHpvCxvKhQc3F1kwyrf73b5vQfo9-prnMQgv_sv4igTqhjcEIonFWRtZjB1KXHyIptYFWA",
);

#[test]
fn fixed_key_and_payload_give_the_fixed_tag_and_token() {
    let payload = transcript_payload();
    assert_eq!(payload.len(), LOCAL_OWNER_PROOF_PAYLOAD_BYTES);
    assert_eq!(fixed_claims().to_payload().as_slice(), payload.as_slice());

    // Independent oracle: AWS-LC's HMAC-SHA512 over the domain prefix and the whole payload.
    let oracle_key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA512, &fixed_key());
    let mut transcript = b"switchboard/local-owner-proof/v1\0".to_vec();
    transcript.extend(&payload);
    let tag = aws_lc_rs::hmac::sign(&oracle_key, &transcript);
    assert_eq!(tag.as_ref().len(), LOCAL_OWNER_PROOF_TAG_BYTES);
    let expected = format!(
        "lop1.{}.{}",
        URL_SAFE_NO_PAD.encode(&payload),
        URL_SAFE_NO_PAD.encode(tag.as_ref())
    );

    let token = encode_token(&fixed_key(), fixed_claims());
    assert_eq!(token, expected);
    assert_eq!(token, KNOWN_TOKEN);
    assert_eq!(token.len(), LOCAL_OWNER_PROOF_TOKEN_CHARS);
    assert!(token.is_ascii());
}

#[test]
fn the_known_token_verifies_to_its_claims_until_it_expires() {
    let verifier = fixed_authority().verifier();
    let verified = verifier
        .verify(KNOWN_TOKEN, &machine(), ISSUED_AT_MS + 59_999)
        .unwrap();
    assert_eq!(
        verified,
        VerifiedLocalOwnerProof {
            machine_id: machine(),
            os_uid: OWNER_UID,
            enrolled_owner_person_id: owner(),
            issued_at_ms: ISSUED_AT_MS,
            expires_at_ms: ISSUED_AT_MS + 60_000,
            proof_id: Uuid::parse_str(PROOF_ID).unwrap(),
        }
    );
    assert_eq!(
        verifier.verify(KNOWN_TOKEN, &machine(), ISSUED_AT_MS + 60_000),
        Err(LocalOwnerProofRefusal::Expired)
    );
}

/// Every single bit of the 184-character token, flipped in turn: a complete walk of one-bit
/// tampering. A flip in the prefix stops at the prefix check, and no flip anywhere reaches a
/// claim check, because the shape and the tag are checked before any claim is read.
#[test]
fn every_single_bit_flip_in_prefix_payload_or_tag_is_refused_before_any_claim_is_read() {
    let verifier = fixed_authority().verifier();
    let bytes = KNOWN_TOKEN.as_bytes();
    let payload_end = TOKEN_PREFIX.len() + 92;
    let mut regions_seen = [false; 3];
    for index in 0..bytes.len() {
        for bit in 0..8 {
            let mut tampered = bytes.to_vec();
            tampered[index] ^= 1 << bit;
            let Ok(text) = String::from_utf8(tampered) else {
                continue;
            };
            let refusal = verifier
                .verify(&text, &machine(), ISSUED_AT_MS)
                .expect_err("a tampered token must be refused");
            let region = if index < TOKEN_PREFIX.len() {
                0
            } else if index < payload_end {
                1
            } else {
                2
            };
            regions_seen[region] = true;
            if region == 0 {
                assert!(
                    matches!(
                        refusal,
                        LocalOwnerProofRefusal::MissingPrefix
                            | LocalOwnerProofRefusal::SegmentCount
                    ),
                    "prefix byte {index} bit {bit}: {refusal:?}"
                );
            }
            assert!(
                matches!(
                    refusal,
                    LocalOwnerProofRefusal::MissingPrefix
                        | LocalOwnerProofRefusal::SegmentCount
                        | LocalOwnerProofRefusal::NotCanonicalBase64
                        | LocalOwnerProofRefusal::WrongLength
                        | LocalOwnerProofRefusal::TagMismatch
                ),
                "byte {index} bit {bit} reached a claim check: {refusal:?}"
            );
        }
    }
    assert_eq!(regions_seen, [true; 3]);
}

#[test]
fn a_foreign_or_truncated_tag_is_refused() {
    let verifier = fixed_authority().verifier();
    let mut foreign_key = fixed_key();
    foreign_key[0] ^= 0xff;
    let foreign = encode_token(&foreign_key, fixed_claims());
    assert_eq!(
        verifier.verify(&foreign, &machine(), ISSUED_AT_MS),
        Err(LocalOwnerProofRefusal::TagMismatch)
    );
    let truncated = KNOWN_TOKEN.get(..KNOWN_TOKEN.len() - 22).unwrap();
    assert_eq!(
        verifier.verify(truncated, &machine(), ISSUED_AT_MS),
        Err(LocalOwnerProofRefusal::WrongLength)
    );
    let padded = format!("{KNOWN_TOKEN}=");
    assert_eq!(
        verifier.verify(&padded, &machine(), ISSUED_AT_MS),
        Err(LocalOwnerProofRefusal::NotCanonicalBase64)
    );
}

/// Claims are checked only once the tag holds; each correctly tagged wrong claim is refused
/// with its own check.
#[test]
fn correctly_tagged_wrong_claims_are_each_refused() {
    let verifier = fixed_authority().verifier();
    let not_v7 = *Uuid::parse_str("019f0000-0000-4000-8000-000000000006")
        .unwrap()
        .as_bytes();
    let cases: [(ProofClaims, LocalOwnerProofRefusal); 7] = [
        (
            ProofClaims {
                version: 0x02,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::UnsupportedVersion,
        ),
        (
            ProofClaims {
                machine_id: id_bytes(OTHER_MACHINE),
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::WrongMachine,
        ),
        (
            ProofClaims {
                os_uid: OWNER_UID + 1,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::WrongOsUser,
        ),
        (
            ProofClaims {
                proof_id: not_v7,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::NotUuidV7,
        ),
        (
            ProofClaims {
                enrolled_owner_person_id: not_v7,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::NotUuidV7,
        ),
        (
            ProofClaims {
                expires_at_ms: ISSUED_AT_MS,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::InvalidLifetime,
        ),
        (
            ProofClaims {
                expires_at_ms: ISSUED_AT_MS + LOCAL_OWNER_PROOF_TTL_MS + 1,
                ..fixed_claims()
            },
            LocalOwnerProofRefusal::InvalidLifetime,
        ),
    ];
    for (claims, refusal) in cases {
        let token = encode_token(&fixed_key(), claims);
        assert_eq!(
            verifier.verify(&token, &machine(), ISSUED_AT_MS),
            Err(refusal),
            "{claims:?}"
        );
    }
}

#[test]
fn a_proof_issued_before_a_rotation_is_refused_and_a_fresh_one_admitted() {
    let authority = LocalOwnerProofAuthority::new(OWNER_UID).unwrap();
    let (issuer, verifier) = (authority.issuer(), authority.verifier());
    let before = issuer.issue(&machine(), &owner(), ISSUED_AT_MS).unwrap();
    assert!(verifier.verify(&before, &machine(), ISSUED_AT_MS).is_ok());

    authority.rotate().unwrap();

    assert_eq!(
        verifier.verify(&before, &machine(), ISSUED_AT_MS),
        Err(LocalOwnerProofRefusal::TagMismatch)
    );
    let after = issuer.issue(&machine(), &owner(), ISSUED_AT_MS).unwrap();
    assert_eq!(
        verifier
            .verify(&after, &machine(), ISSUED_AT_MS)
            .unwrap()
            .enrolled_owner_person_id,
        owner()
    );
}

#[test]
fn two_authorities_never_admit_each_others_proofs() {
    let first = LocalOwnerProofAuthority::new(OWNER_UID).unwrap();
    let second = LocalOwnerProofAuthority::new(OWNER_UID).unwrap();
    let token = first
        .issuer()
        .issue(&machine(), &owner(), ISSUED_AT_MS)
        .unwrap();
    assert_eq!(
        second.verifier().verify(&token, &machine(), ISSUED_AT_MS),
        Err(LocalOwnerProofRefusal::TagMismatch)
    );
}

/// Issued proofs for drawn owners and times verify to what was issued for exactly 60 seconds,
/// carry a UUIDv7 proof id stamped with the issue time, and a drawn single-bit flip is refused.
///
/// Wrong-build falsifiers: an issuer that stamped the wrong owner or lifetime, a verifier that
/// admitted at or after expiry, or one that skipped the tag on some payloads.
#[test]
fn hegel_issued_proofs_round_trip_for_their_lifetime_and_refuse_tampering() {
    let mut reach = ReachTracker::new(&[
        "admitted_inside_lifetime",
        "refused_at_or_after_expiry",
        "refused_exactly_at_expiry",
        "tamper_refused",
    ]);
    let authority = LocalOwnerProofAuthority::new(OWNER_UID).unwrap();
    let (issuer, verifier) = (authority.issuer(), authority.verifier());
    hegel::Hegel::new(|case: hegel::TestCase| {
        let millis = case.draw(gs::integers::<u64>().min_value(1).max_value(1 << 47));
        let random = case.draw(gs::integers::<u64>());
        let person = uuid::Builder::from_unix_timestamp_millis(millis, &{
            let mut bytes = [0_u8; 10];
            bytes[..8].copy_from_slice(&random.to_be_bytes());
            bytes
        })
        .into_uuid();
        let person: PersonId = person.hyphenated().to_string().parse().unwrap();
        let issued_at = case.draw(gs::integers::<u64>().min_value(1).max_value(1 << 47));
        let token = issuer.issue(&machine(), &person, issued_at).unwrap();
        assert_eq!(token.len(), LOCAL_OWNER_PROOF_TOKEN_CHARS);

        // Half the draws sit on the expiry boundary itself: one before, at and one after.
        let elapsed = if case.draw(gs::booleans()) {
            LOCAL_OWNER_PROOF_TTL_MS - 1 + case.draw(gs::integers::<u64>().max_value(2))
        } else {
            case.draw(gs::integers::<u64>().max_value(2 * LOCAL_OWNER_PROOF_TTL_MS))
        };
        let outcome = verifier.verify(&token, &machine(), issued_at + elapsed);
        if elapsed < LOCAL_OWNER_PROOF_TTL_MS {
            let verified = outcome.expect("inside its lifetime");
            assert_eq!(verified.enrolled_owner_person_id, person);
            assert_eq!(verified.issued_at_ms, issued_at);
            assert_eq!(verified.expires_at_ms, issued_at + LOCAL_OWNER_PROOF_TTL_MS);
            assert_eq!(verified.proof_id.get_version_num(), 7);
            assert_eq!(
                verified
                    .proof_id
                    .get_timestamp()
                    .map(|stamp| stamp.to_unix()),
                Some((
                    issued_at / 1000,
                    u32::try_from(issued_at % 1000).unwrap() * 1_000_000
                ))
            );
            reach.mark("admitted_inside_lifetime");
        } else {
            assert_eq!(outcome, Err(LocalOwnerProofRefusal::Expired));
            reach.mark("refused_at_or_after_expiry");
            if elapsed == LOCAL_OWNER_PROOF_TTL_MS {
                reach.mark("refused_exactly_at_expiry");
            }
        }

        let index = usize::from(case.draw(gs::integers::<u8>().max_value(183)));
        let bit = case.draw(gs::integers::<u8>().max_value(7));
        let mut tampered = token.into_bytes();
        tampered[index] ^= 1 << bit;
        if let Ok(text) = String::from_utf8(tampered) {
            assert!(verifier.verify(&text, &machine(), issued_at).is_err());
            reach.mark("tamper_refused");
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}
