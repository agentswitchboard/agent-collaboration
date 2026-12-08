//! Known-answer suites a host runs against its real crypto port adapters.
//!
//! Each suite returns one named outcome per case, so a host test can require
//! every case id in [`ML_DSA_65_CASES`], [`HMAC_SHA512_CASES`] and
//! [`SEED_KEY_WRAP_CASES`] and fail on a missing, repeated, extra or failed
//! case. Expected answers come only from `crypto_port_vectors`, never from
//! the adapter under test.
use crate::crypto_port_vectors as vectors;
use fleet_runtime_ports::{
    Aes256GcmKekMaterial, Aes256GcmKeyWrapFixedNonce, HMAC_SHA512_TAG_BYTES, HmacSha512,
    HmacSha512KeyMaterial, KeyWrapFailure, MacTagValidity, MlDsa65Seed, MlDsa65Signature,
    MlDsa65Signing, MlDsa65SigningKey, MlDsa65Verification, SignatureValidity, VerifyFailure,
    WrappedSeed,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// The result of one named known-answer case. `failure` never carries secret
/// bytes, only what differed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CryptoCaseOutcome {
    pub case: String,
    pub failure: Option<String>,
}

impl CryptoCaseOutcome {
    pub fn checked(case: &str, failure: Option<String>) -> Self {
        Self {
            case: case.to_owned(),
            failure,
        }
    }
}

const DERIVES_PINNED_PUBLIC_KEY: &str = "ml-dsa-65.fixed-seed-derives-pinned-public-key";
const VERIFIES_WORKERD_SIGNATURE: &str = "ml-dsa-65.verifies-independent-workerd-signature";
const VERIFIES_TICKET_TRANSCRIPT: &str =
    "ml-dsa-65.verifies-independent-ticket-transcript-signature";
const REFUSES_CONTEXT_SIGNATURE: &str = "ml-dsa-65.refuses-non-empty-context-signature";
const ADDS_NO_DOMAIN_PREFIX: &str = "ml-dsa-65.adds-no-domain-prefix-of-its-own";
const REFUSES_TAMPERED_SIGNATURE: &str = "ml-dsa-65.refuses-tampered-signature";
const OWN_SIGNATURE_VERIFIES: &str = "ml-dsa-65.own-ticket-transcript-signature-verifies";
const GENERATED_SEEDS_ARE_FRESH: &str = "ml-dsa-65.generated-seeds-are-fresh";

pub const ML_DSA_65_CASES: &[&str] = &[
    DERIVES_PINNED_PUBLIC_KEY,
    VERIFIES_WORKERD_SIGNATURE,
    VERIFIES_TICKET_TRANSCRIPT,
    REFUSES_CONTEXT_SIGNATURE,
    ADDS_NO_DOMAIN_PREFIX,
    REFUSES_TAMPERED_SIGNATURE,
    OWN_SIGNATURE_VERIFIES,
    GENERATED_SEEDS_ARE_FRESH,
];

pub const HMAC_SHA512_CASES: &[&str] = &[
    "hmac-sha512.rfc4231-case-1",
    "hmac-sha512.rfc4231-case-2",
    "hmac-sha512.rfc4231-case-3",
    "hmac-sha512.rfc4231-case-4",
    "hmac-sha512.rfc4231-case-6",
    "hmac-sha512.rfc4231-case-7",
];

const SEAL_MATCHES_PINNED_ENVELOPE: &str = "seed-key-wrap.fixed-nonce-seal-matches-pinned-envelope";
const OPENS_PINNED_ENVELOPE: &str = "seed-key-wrap.opens-pinned-envelope";
const REFUSES_TAMPERED_AAD: &str = "seed-key-wrap.refuses-tampered-aad-after-valid-open";
const REFUSES_TAMPERED_SEALED_BYTES: &str = "seed-key-wrap.refuses-tampered-ciphertext-or-tag";
const REFUSES_ANOTHER_KEK: &str = "seed-key-wrap.refuses-another-kek";
const PRODUCTION_NONCES_ARE_FRESH: &str = "seed-key-wrap.production-seals-draw-fresh-nonces";

pub const SEED_KEY_WRAP_CASES: &[&str] = &[
    SEAL_MATCHES_PINNED_ENVELOPE,
    OPENS_PINNED_ENVELOPE,
    REFUSES_TAMPERED_AAD,
    REFUSES_TAMPERED_SEALED_BYTES,
    REFUSES_ANOTHER_KEK,
    PRODUCTION_NONCES_ARE_FRESH,
];

/// Worker-only custody cases (Track 1 §4.5, disposition F3), run by the
/// compiled Worker on its production-style handle.
pub const WORKER_CUSTODY_CASES: &[&str] = &[
    WORKER_SEED_KEY_IS_NON_EXTRACTABLE,
    WORKER_PRIVATE_EXPORT_IS_REFUSED,
    WORKER_GET_PUBLIC_KEY_DERIVES_PINNED_KEY,
    WORKER_SAME_HANDLE_SIGNS,
    WORKER_SYNTHETIC_KEY_EXPORTS_PINNED_FORMS,
];
pub const WORKER_SEED_KEY_IS_NON_EXTRACTABLE: &str = "worker-custody.seed-key-is-non-extractable";
pub const WORKER_PRIVATE_EXPORT_IS_REFUSED: &str =
    "worker-custody.private-export-of-the-handle-is-refused";
pub const WORKER_GET_PUBLIC_KEY_DERIVES_PINNED_KEY: &str =
    "worker-custody.get-public-key-derives-the-pinned-key";
pub const WORKER_SAME_HANDLE_SIGNS: &str =
    "worker-custody.the-same-handle-signs-a-verifiable-signature";
pub const WORKER_SYNTHETIC_KEY_EXPORTS_PINNED_FORMS: &str =
    "worker-custody.synthetic-extractable-key-exports-pinned-spki-and-pkcs8";

/// What the compiled Worker reports from one known-answer run.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkerKnownAnswerReport {
    /// `navigator.userAgent` inside the Worker.
    pub runtime: String,
    pub ml_dsa_65: Vec<CryptoCaseOutcome>,
    pub hmac_sha512: Vec<CryptoCaseOutcome>,
    pub seed_key_wrap: Vec<CryptoCaseOutcome>,
    pub worker_custody: Vec<CryptoCaseOutcome>,
    pub ticket_v1: Vec<CryptoCaseOutcome>,
}

/// Fails when the outcomes are not exactly `expected`, each once and each
/// without failure.
pub fn require_every_case_passed(
    expected: &[&str],
    outcomes: &[CryptoCaseOutcome],
) -> Result<(), String> {
    let mut problems = Vec::new();
    for case in expected {
        let runs: Vec<_> = outcomes.iter().filter(|o| o.case == *case).collect();
        match runs.as_slice() {
            [] => problems.push(format!("{case}: missing")),
            [only] => {
                if let Some(failure) = &only.failure {
                    problems.push(format!("{case}: {failure}"));
                }
            }
            _ => problems.push(format!("{case}: ran {} times", runs.len())),
        }
    }
    for outcome in outcomes {
        if !expected.contains(&outcome.case.as_str()) {
            problems.push(format!("{}: not an expected case", outcome.case));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn joined_failures(failures: Vec<String>) -> Option<String> {
    (!failures.is_empty()).then(|| failures.join("; "))
}

fn fixed_seed() -> MlDsa65Seed {
    MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED))
}

fn flip_bit(bytes: &mut [u8], bit: usize) {
    if let Some(byte) = bytes.get_mut(bit / 8) {
        *byte ^= 1 << (bit % 8);
    }
}

fn expect_validity(
    observed: Result<SignatureValidity, VerifyFailure>,
    expected: SignatureValidity,
) -> Option<String> {
    match observed {
        Ok(validity) if validity == expected => None,
        other => Some(format!("expected {expected:?}, observed {other:?}")),
    }
}

/// Signs the pinned ticket transcript with the fixed seed through `signing`,
/// so another host's verifier can check this host's signature.
pub async fn sign_ticket_transcript_with_fixed_seed<S: MlDsa65Signing>(
    signing: &S,
) -> Result<Box<MlDsa65Signature>, String> {
    let key = signing
        .ml_dsa_65_signing_key_from_seed(&fixed_seed())
        .await
        .map_err(|failure| format!("signing key: {failure:?}"))?;
    signing
        .sign_ml_dsa_65(&key, vectors::TICKET_V1_SIGNED_MESSAGE)
        .await
        .map(Box::new)
        .map_err(|failure| format!("sign: {failure:?}"))
}

/// Verifies another host's signature over the pinned ticket transcript.
pub async fn verify_foreign_ticket_transcript_signature<V: MlDsa65Verification>(
    verification: &V,
    foreign_signature: &MlDsa65Signature,
) -> Option<String> {
    expect_validity(
        verification
            .verify_ml_dsa_65(
                &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW,
                vectors::TICKET_V1_SIGNED_MESSAGE,
                foreign_signature,
            )
            .await,
        SignatureValidity::Valid,
    )
}

pub async fn run_ml_dsa_65_known_answers<S, V>(
    signing: &S,
    verification: &V,
) -> Vec<CryptoCaseOutcome>
where
    S: MlDsa65Signing,
    V: MlDsa65Verification,
{
    let public_key = &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW;
    let ticket_signature = &vectors::TICKET_V1_SIGNATURE;
    let mut outcomes = Vec::new();

    let derived = signing.ml_dsa_65_signing_key_from_seed(&fixed_seed()).await;
    outcomes.push(CryptoCaseOutcome::checked(
        DERIVES_PINNED_PUBLIC_KEY,
        match &derived {
            Ok(key) if key.public_key() == public_key => None,
            Ok(_) => Some("derived public key differs from the pinned key".to_owned()),
            Err(failure) => Some(format!("signing key: {failure:?}")),
        },
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        VERIFIES_WORKERD_SIGNATURE,
        expect_validity(
            verification
                .verify_ml_dsa_65(
                    public_key,
                    vectors::ML_DSA_65_SPIKE_MESSAGE,
                    &vectors::ML_DSA_65_SPIKE_WORKERD_SIGNATURE,
                )
                .await,
            SignatureValidity::Valid,
        ),
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        VERIFIES_TICKET_TRANSCRIPT,
        expect_validity(
            verification
                .verify_ml_dsa_65(
                    public_key,
                    vectors::TICKET_V1_SIGNED_MESSAGE,
                    ticket_signature,
                )
                .await,
            SignatureValidity::Valid,
        ),
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        REFUSES_CONTEXT_SIGNATURE,
        expect_validity(
            verification
                .verify_ml_dsa_65(
                    public_key,
                    vectors::ML_DSA_65_SPIKE_MESSAGE,
                    &vectors::ML_DSA_65_SPIKE_WORKERD_CONTEXT_SIGNATURE,
                )
                .await,
            SignatureValidity::Invalid,
        ),
    ));

    // The pinned signature covers prefix ‖ body. A port that prefixed the
    // message itself would accept it over the bare body.
    outcomes.push(CryptoCaseOutcome::checked(
        ADDS_NO_DOMAIN_PREFIX,
        expect_validity(
            verification
                .verify_ml_dsa_65(public_key, vectors::TICKET_V1_BODY, ticket_signature)
                .await,
            SignatureValidity::Invalid,
        ),
    ));

    let mut tamper_failures = Vec::new();
    for bit in [0, 13_232, 26_471] {
        let mut tampered = Box::new(*ticket_signature);
        flip_bit(tampered.as_mut_slice(), bit);
        if let Some(failure) = expect_validity(
            verification
                .verify_ml_dsa_65(public_key, vectors::TICKET_V1_SIGNED_MESSAGE, &tampered)
                .await,
            SignatureValidity::Invalid,
        ) {
            tamper_failures.push(format!("bit {bit}: {failure}"));
        }
    }
    outcomes.push(CryptoCaseOutcome::checked(
        REFUSES_TAMPERED_SIGNATURE,
        joined_failures(tamper_failures),
    ));

    let own = sign_ticket_transcript_with_fixed_seed(signing).await;
    outcomes.push(CryptoCaseOutcome::checked(
        OWN_SIGNATURE_VERIFIES,
        match own {
            Ok(signature) => {
                verify_foreign_ticket_transcript_signature(verification, &signature).await
            }
            Err(failure) => Some(failure),
        },
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        GENERATED_SEEDS_ARE_FRESH,
        match (
            signing.generate_ml_dsa_65_seed(),
            signing.generate_ml_dsa_65_seed(),
        ) {
            (Ok(first), Ok(second))
                if first.expose_secret_bytes() != second.expose_secret_bytes() =>
            {
                None
            }
            (Ok(_), Ok(_)) => Some("two generated seeds are equal".to_owned()),
            (first, second) => Some(format!(
                "generation failed: {:?} {:?}",
                first.err(),
                second.err()
            )),
        },
    ));

    outcomes
}

pub async fn run_hmac_sha512_known_answers<H: HmacSha512>(hmac: &H) -> Vec<CryptoCaseOutcome> {
    let mut outcomes = Vec::new();
    for answer in &vectors::HMAC_SHA512_RFC4231_CASES {
        outcomes.push(CryptoCaseOutcome::checked(
            answer.case,
            check_hmac_known_answer(hmac, answer).await.err(),
        ));
    }
    outcomes
}

async fn check_hmac_known_answer<H: HmacSha512>(
    hmac: &H,
    answer: &vectors::HmacSha512KnownAnswer,
) -> Result<(), String> {
    let material = HmacSha512KeyMaterial::from_secret_bytes(Zeroizing::new(answer.key.to_vec()))
        .map_err(|_| "pinned key is empty".to_owned())?;
    let key = hmac
        .import_hmac_sha512_key(material)
        .await
        .map_err(|failure| format!("import: {failure:?}"))?;
    let tag = hmac
        .compute_hmac_sha512(&key, answer.data)
        .await
        .map_err(|failure| format!("compute: {failure:?}"))?;
    if tag != answer.tag {
        return Err("computed tag differs from RFC 4231".to_owned());
    }
    let verify = |candidate: Vec<u8>| {
        let key = &key;
        async move { hmac.verify_hmac_sha512(key, answer.data, &candidate).await }
    };
    if verify(answer.tag.to_vec()).await != Ok(MacTagValidity::Valid) {
        return Err("the RFC 4231 tag does not verify".to_owned());
    }
    for bit in 0..HMAC_SHA512_TAG_BYTES * 8 {
        let mut flipped = answer.tag.to_vec();
        flip_bit(&mut flipped, bit);
        if verify(flipped).await != Ok(MacTagValidity::Invalid) {
            return Err(format!("tag with bit {bit} flipped is not Invalid"));
        }
    }
    for length in [0, 32, HMAC_SHA512_TAG_BYTES - 1] {
        let truncated = answer.tag.iter().copied().take(length).collect();
        if verify(truncated).await != Ok(MacTagValidity::Invalid) {
            return Err(format!("tag truncated to {length} bytes is not Invalid"));
        }
    }
    let mut extended = answer.tag.to_vec();
    extended.push(0);
    if verify(extended).await != Ok(MacTagValidity::Invalid) {
        return Err("tag extended to 65 bytes is not Invalid".to_owned());
    }
    Ok(())
}

fn pinned_wrapped_seed() -> WrappedSeed {
    WrappedSeed::from_parts(
        vectors::ENVELOPE_V1_NONCE,
        vectors::ENVELOPE_V1_CIPHERTEXT_AND_TAG,
    )
}

fn expect_unauthenticated(observed: Result<MlDsa65Seed, KeyWrapFailure>) -> Option<String> {
    match observed {
        Err(KeyWrapFailure::Unauthenticated) => None,
        Ok(_) => Some("opened and produced a seed".to_owned()),
        Err(other) => Some(format!("expected Unauthenticated, observed {other:?}")),
    }
}

fn opened_fixed_seed(observed: &Result<MlDsa65Seed, KeyWrapFailure>) -> Option<String> {
    match observed {
        Ok(seed) if *seed.expose_secret_bytes() == vectors::ML_DSA_65_FIXED_SEED => None,
        Ok(_) => Some("opened a different seed".to_owned()),
        Err(failure) => Some(format!("open: {failure:?}")),
    }
}

pub async fn run_seed_key_wrap_known_answers<W>(wrap: &W) -> Vec<CryptoCaseOutcome>
where
    W: Aes256GcmKeyWrapFixedNonce,
{
    let kek = match wrap
        .import_kek(Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(
            vectors::ENVELOPE_V1_KEK,
        )))
        .await
    {
        Ok(kek) => kek,
        Err(failure) => {
            return SEED_KEY_WRAP_CASES
                .iter()
                .map(|case| CryptoCaseOutcome::checked(case, Some(format!("import: {failure:?}"))))
                .collect();
        }
    };
    let aad = vectors::ENVELOPE_V1_AAD;
    let pinned = pinned_wrapped_seed();
    let mut outcomes = Vec::new();

    let fixed = wrap
        .seal_seed_with_fixed_nonce(&kek, &fixed_seed(), vectors::ENVELOPE_V1_NONCE, aad)
        .await;
    outcomes.push(CryptoCaseOutcome::checked(
        SEAL_MATCHES_PINNED_ENVELOPE,
        match fixed {
            Ok(wrapped) if wrapped == pinned => None,
            Ok(_) => Some("sealed bytes differ from the pinned envelope".to_owned()),
            Err(failure) => Some(format!("seal: {failure:?}")),
        },
    ));

    let valid_open = opened_fixed_seed(&wrap.open_seed(&kek, &pinned, aad).await);
    outcomes.push(CryptoCaseOutcome::checked(
        OPENS_PINNED_ENVELOPE,
        valid_open.clone(),
    ));

    let mut aad_failures = Vec::new();
    if let Some(failure) = valid_open {
        aad_failures.push(format!("the valid open did not succeed first: {failure}"));
    }
    for bit in [0, aad.len() * 4, aad.len() * 8 - 1] {
        let mut tampered = aad.to_vec();
        flip_bit(&mut tampered, bit);
        if let Some(failure) =
            expect_unauthenticated(wrap.open_seed(&kek, &pinned, &tampered).await)
        {
            aad_failures.push(format!("aad bit {bit}: {failure}"));
        }
    }
    outcomes.push(CryptoCaseOutcome::checked(
        REFUSES_TAMPERED_AAD,
        joined_failures(aad_failures),
    ));

    let mut sealed_failures = Vec::new();
    for bit in [0, 255, 256, 383] {
        let mut sealed = vectors::ENVELOPE_V1_CIPHERTEXT_AND_TAG;
        flip_bit(&mut sealed, bit);
        let tampered = WrappedSeed::from_parts(vectors::ENVELOPE_V1_NONCE, sealed);
        if let Some(failure) = expect_unauthenticated(wrap.open_seed(&kek, &tampered, aad).await) {
            sealed_failures.push(format!("sealed bit {bit}: {failure}"));
        }
    }
    let mut nonce = vectors::ENVELOPE_V1_NONCE;
    flip_bit(&mut nonce, 0);
    let wrong_nonce = WrappedSeed::from_parts(nonce, vectors::ENVELOPE_V1_CIPHERTEXT_AND_TAG);
    if let Some(failure) = expect_unauthenticated(wrap.open_seed(&kek, &wrong_nonce, aad).await) {
        sealed_failures.push(format!("nonce: {failure}"));
    }
    outcomes.push(CryptoCaseOutcome::checked(
        REFUSES_TAMPERED_SEALED_BYTES,
        joined_failures(sealed_failures),
    ));

    let other_kek = wrap
        .import_kek(Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(
            [0x41; 32],
        )))
        .await;
    outcomes.push(CryptoCaseOutcome::checked(
        REFUSES_ANOTHER_KEK,
        match other_kek {
            Ok(other) => expect_unauthenticated(wrap.open_seed(&other, &pinned, aad).await),
            Err(failure) => Some(format!("import: {failure:?}")),
        },
    ));

    let first = wrap.seal_seed(&kek, &fixed_seed(), aad).await;
    let second = wrap.seal_seed(&kek, &fixed_seed(), aad).await;
    let fresh_nonces = match (first, second) {
        (Ok(first), Ok(second)) if first.nonce() == second.nonce() => {
            Some("two production seals reused a nonce".to_owned())
        }
        (Ok(first), Ok(second)) => {
            let mut failures = Vec::new();
            for wrapped in [&first, &second] {
                if let Some(failure) = opened_fixed_seed(&wrap.open_seed(&kek, wrapped, aad).await)
                {
                    failures.push(failure);
                }
            }
            joined_failures(failures)
        }
        (first, second) => Some(format!("seal failed: {:?} {:?}", first.err(), second.err())),
    };
    outcomes.push(CryptoCaseOutcome::checked(
        PRODUCTION_NONCES_ARE_FRESH,
        fresh_nonces,
    ));

    outcomes
}
