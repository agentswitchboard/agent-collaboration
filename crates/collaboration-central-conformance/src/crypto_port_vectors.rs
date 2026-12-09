//! Pinned known answers for the runtime crypto ports (pq/DEL-01).
//!
//! Provenance: every file under `crypto_port_vectors/fixtures/` was produced
//! on 2026-12-08 by Node v26.11.1 WebCrypto and `node:crypto` (OpenSSL),
//! independent of both aws-lc-rs and workerd, with the generator's
//! self-checks passing:
//! - `ml_dsa_65_fixed_seed*`: FIPS 204 seed `00..1f` → raw public key, SPKI
//!   and seed-form PKCS#8 (spike receipt S1–S4).
//! - `ml_dsa_65_spike_*`: workerd 1.20261012.1 signatures copied from the
//!   spike result `interop-2026-12-08T12-50-12.058Z.json` (fixed-seed vector).
//!   The context signature used context `switchboard-test`; the generator
//!   checked that it verifies under that context and not under the empty one
//!   (S7, S16).
//! - `ticket_v1_*`: one canonical ticket v1 body built from Track 1 §1.1
//!   outside any Rust encoder, its signed message (domain prefix ‖ body), an
//!   empty-context signature under the fixed seed, and the unpadded base64url
//!   token as ASCII.
//! - `envelope_v1_*`: Track 1 §4.2 with a fixed KEK (`40..5f`), nonce
//!   (`60..6b`), the fixed seed and fixed row ids; the AAD and the 99-byte
//!   envelope.
//! - `hmac_sha512_rfc4231_*`: RFC 4231 cases 1–4, 6 and 7 (case 5 is a
//!   truncated tag, which the port never produces), each checked against
//!   `node:crypto`.
//!
//! Fixed-size values are typed arrays, so a fixture of the wrong length does
//! not compile.

macro_rules! fixture {
    ($($file_part:literal),+) => {
        include_bytes!(concat!("crypto_port_vectors/fixtures/", $($file_part),+))
    };
}

pub const ML_DSA_65_FIXED_SEED: [u8; 32] = *fixture!("ml_dsa_65_fixed_seed.bin");
pub const ML_DSA_65_FIXED_SEED_PUBLIC_RAW: [u8; 1_952] =
    *fixture!("ml_dsa_65_fixed_seed_public_raw.bin");
pub const ML_DSA_65_FIXED_SEED_SPKI: [u8; 1_974] = *fixture!("ml_dsa_65_fixed_seed_spki.bin");
pub const ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM: [u8; 54] =
    *fixture!("ml_dsa_65_fixed_seed_pkcs8_seed_form.bin");
pub const ML_DSA_65_SPIKE_MESSAGE: &[u8] = fixture!("ml_dsa_65_spike_message.bin");
pub const ML_DSA_65_SPIKE_WORKERD_SIGNATURE: [u8; 3_309] =
    *fixture!("ml_dsa_65_spike_workerd_signature.bin");
pub const ML_DSA_65_SPIKE_WORKERD_CONTEXT_SIGNATURE: [u8; 3_309] =
    *fixture!("ml_dsa_65_spike_workerd_context_signature.bin");
pub const ML_DSA_65_SPIKE_CONTEXT: &[u8] = fixture!("ml_dsa_65_spike_context.bin");

pub const TICKET_V1_BODY: &[u8] = fixture!("ticket_v1_body.bin");
pub const TICKET_V1_SIGNED_MESSAGE: &[u8] = fixture!("ticket_v1_signed_message.bin");
pub const TICKET_V1_SIGNATURE: [u8; 3_309] = *fixture!("ticket_v1_signature.bin");
pub const TICKET_V1_TOKEN_ASCII: &[u8] = fixture!("ticket_v1_token_ascii.bin");

pub const ENVELOPE_V1_KEK: [u8; 32] = *fixture!("envelope_v1_kek.bin");
pub const ENVELOPE_V1_NONCE: [u8; 12] = *fixture!("envelope_v1_nonce.bin");
pub const ENVELOPE_V1_KEK_ID_ASCII: [u8; 36] = *fixture!("envelope_v1_kek_id_ascii.bin");
pub const ENVELOPE_V1_ORGANIZATION_ID_ASCII: [u8; 36] =
    *fixture!("envelope_v1_organization_id_ascii.bin");
pub const ENVELOPE_V1_KID_ASCII: [u8; 36] = *fixture!("envelope_v1_kid_ascii.bin");
pub const ENVELOPE_V1_AAD: &[u8] = fixture!("envelope_v1_aad.bin");
pub const ENVELOPE_V1_CIPHERTEXT_AND_TAG: [u8; 48] =
    *fixture!("envelope_v1_ciphertext_and_tag.bin");
pub const ENVELOPE_V1_BYTES: [u8; 99] = *fixture!("envelope_v1_bytes.bin");

/// One RFC 4231 HMAC-SHA-512 case.
pub struct HmacSha512KnownAnswer {
    pub case: &'static str,
    pub key: &'static [u8],
    pub data: &'static [u8],
    pub tag: [u8; 64],
}

macro_rules! rfc4231_case {
    ($case:literal) => {
        HmacSha512KnownAnswer {
            case: concat!("hmac-sha512.rfc4231-case-", $case),
            key: fixture!("hmac_sha512_rfc4231_case", $case, "_key.bin"),
            data: fixture!("hmac_sha512_rfc4231_case", $case, "_data.bin"),
            tag: *fixture!("hmac_sha512_rfc4231_case", $case, "_tag.bin"),
        }
    };
}

pub const HMAC_SHA512_RFC4231_CASES: [HmacSha512KnownAnswer; 6] = [
    rfc4231_case!("1"),
    rfc4231_case!("2"),
    rfc4231_case!("3"),
    rfc4231_case!("4"),
    rfc4231_case!("6"),
    rfc4231_case!("7"),
];
