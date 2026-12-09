//! Envelope v1 codec, KEK document validation, and §4.3 seal/unwrap rules
//! for Central ML-DSA-65 ticket signing keys (Track 1 v5 §4.2–§4.6).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    AES_256_GCM_KEY_BYTES, AES_256_GCM_NONCE_BYTES, Aes256GcmKekMaterial, Aes256GcmKeyWrap,
    KeyWrapFailure, ML_DSA_65_PUBLIC_KEY_BYTES, MlDsa65PublicKey, MlDsa65Seed, MlDsa65Signing,
    MlDsa65SigningKey, WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES, WrappedSeed, canonical_uuid_v7,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use zeroize::Zeroizing;

/// Exact Envelope v1 length: `1 + 1 + 1 + 36 + 12 + 32 + 16 = 99` bytes.
pub const ENVELOPE_V1_BYTES: usize = 99;
pub const ENVELOPE_V1_VERSION: u8 = 0x01;
pub const ENVELOPE_V1_AEAD_AES_256_GCM: u8 = 0x01;
pub const ENVELOPE_V1_KEK_ID_BYTES: usize = 36;
pub const ENVELOPE_V1_AAD_PREFIX: &[u8] = b"switchboard/central/ticket-signing-key-wrap";
pub const ENVELOPE_V1_AEAD_NAME: &str = "aes-256-gcm";
pub const TICKET_KEY_ALGORITHM: &str = "ML-DSA-65";
pub const TICKET_KEY_PURPOSE: &str = "workspace_capability_ticket";

/// Canonical lowercase UUIDv7 ASCII identifier (36 bytes) for a KEK.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KekId(String);

impl KekId {
    pub fn parse(raw: &str) -> Result<Self, KekDocumentError> {
        if raw.len() != ENVELOPE_V1_KEK_ID_BYTES || !canonical_uuid_v7(raw) {
            return Err(KekDocumentError::InvalidKekId);
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn parse_bytes(raw: &[u8]) -> Result<Self, KekDocumentError> {
        let text = std::str::from_utf8(raw).map_err(|_| KekDocumentError::InvalidKekId)?;
        Self::parse(text)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl TryFrom<String> for KekId {
    type Error = KekDocumentError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<KekId> for String {
    fn from(value: KekId) -> Self {
        value.0
    }
}

impl fmt::Display for KekId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Role of an entry in `TICKET_KEY_WRAP_KEKS` / the Tokio KEK file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KekRole {
    Write,
    Read,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum KekDocumentError {
    #[error("KEK document is malformed JSON")]
    MalformedJson,
    #[error("KEK document must contain at least one entry")]
    EmptyDocument,
    #[error("KEK entry carries an invalid canonical lowercase UUIDv7 kek_id")]
    InvalidKekId,
    #[error("KEK entry carries a zero generation")]
    ZeroGeneration,
    #[error("KEK document contains a duplicate kek_id")]
    DuplicateKekId,
    #[error("KEK document generations must be strictly increasing and unique")]
    NonIncreasingGeneration,
    #[error("KEK document must contain exactly one write entry")]
    InvalidWriteRoleCount,
    #[error("KEK entry key_b64url is not canonical 32-byte unpadded base64url")]
    InvalidKeyMaterial,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKekEntry {
    kek_id: String,
    generation: u32,
    key_b64url: String,
    role: KekRole,
}

/// One validated KEK entry; secret bytes zeroize on drop and never appear in `Debug`.
pub struct KekEntry {
    kek_id: KekId,
    generation: u32,
    role: KekRole,
    key_bytes: Zeroizing<[u8; AES_256_GCM_KEY_BYTES]>,
}

impl KekEntry {
    #[must_use]
    pub fn kek_id(&self) -> &KekId {
        &self.kek_id
    }

    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    #[must_use]
    pub const fn role(&self) -> KekRole {
        self.role
    }

    #[must_use]
    pub fn material(&self) -> Aes256GcmKekMaterial {
        Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(*self.key_bytes))
    }
}

impl fmt::Debug for KekEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KekEntry")
            .field("kek_id", &self.kek_id)
            .field("generation", &self.generation)
            .field("role", &self.role)
            .field("key_bytes", &"<redacted>")
            .finish()
    }
}

/// Validated KEK document (Track 1 §4.6): exactly one `write` KEK, unique
/// `kek_id`s, strictly increasing positive `generation`s, canonical 32-B keys.
pub struct KekDocument {
    entries: Vec<KekEntry>,
    by_id: BTreeMap<KekId, usize>,
    write_index: usize,
}

impl KekDocument {
    /// Parses and validates a JSON KEK document, failing closed on any defect.
    pub fn parse_json(raw: &str) -> Result<Self, KekDocumentError> {
        let parsed: Vec<RawKekEntry> =
            serde_json::from_str(raw).map_err(|_| KekDocumentError::MalformedJson)?;
        if parsed.is_empty() {
            return Err(KekDocumentError::EmptyDocument);
        }
        let mut entries = Vec::with_capacity(parsed.len());
        let mut by_id = BTreeMap::new();
        let mut seen_generations = BTreeSet::new();
        let mut prev_generation: Option<u32> = None;
        let mut write_index: Option<usize> = None;

        for raw_entry in parsed {
            let kek_id = KekId::parse(&raw_entry.kek_id)?;
            if raw_entry.generation == 0 {
                return Err(KekDocumentError::ZeroGeneration);
            }
            if prev_generation.is_some_and(|prev| raw_entry.generation <= prev)
                || !seen_generations.insert(raw_entry.generation)
            {
                return Err(KekDocumentError::NonIncreasingGeneration);
            }
            prev_generation = Some(raw_entry.generation);

            let key_bytes = decode_canonical_32b_b64url(&raw_entry.key_b64url)?;
            let idx = entries.len();
            if by_id.insert(kek_id.clone(), idx).is_some() {
                return Err(KekDocumentError::DuplicateKekId);
            }
            if raw_entry.role == KekRole::Write {
                if write_index.is_some() {
                    return Err(KekDocumentError::InvalidWriteRoleCount);
                }
                write_index = Some(idx);
            }
            entries.push(KekEntry {
                kek_id,
                generation: raw_entry.generation,
                role: raw_entry.role,
                key_bytes,
            });
        }

        let Some(write_index) = write_index else {
            return Err(KekDocumentError::InvalidWriteRoleCount);
        };
        Ok(Self {
            entries,
            by_id,
            write_index,
        })
    }

    #[must_use]
    pub fn write_kek(&self) -> &KekEntry {
        // `write_index` is validated inside `parse_json` against `entries.len()`.
        self.entries
            .get(self.write_index)
            .unwrap_or_else(|| unreachable_entry())
    }

    #[must_use]
    pub fn write_generation(&self) -> u32 {
        self.write_kek().generation()
    }

    #[must_use]
    pub fn get(&self, kek_id: &KekId) -> Option<&KekEntry> {
        let idx = *self.by_id.get(kek_id)?;
        self.entries.get(idx)
    }

    #[must_use]
    pub fn entries(&self) -> &[KekEntry] {
        &self.entries
    }
}

#[expect(
    clippy::panic,
    reason = "KekDocument::parse_json guarantees write_index < entries.len()"
)]
fn unreachable_entry() -> ! {
    panic!("KekDocument write_index out of bounds")
}

impl fmt::Debug for KekDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KekDocument")
            .field("entries", &self.entries)
            .field("write_index", &self.write_index)
            .finish()
    }
}

fn decode_canonical_32b_b64url(
    raw: &str,
) -> Result<Zeroizing<[u8; AES_256_GCM_KEY_BYTES]>, KekDocumentError> {
    if raw.contains('=') {
        return Err(KekDocumentError::InvalidKeyMaterial);
    }
    let decoded = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(raw.as_bytes())
            .map_err(|_| KekDocumentError::InvalidKeyMaterial)?,
    );
    if decoded.len() != AES_256_GCM_KEY_BYTES {
        return Err(KekDocumentError::InvalidKeyMaterial);
    }
    if URL_SAFE_NO_PAD.encode(decoded.as_slice()) != raw {
        return Err(KekDocumentError::InvalidKeyMaterial);
    }
    let mut out = Zeroizing::new([0u8; AES_256_GCM_KEY_BYTES]);
    out.copy_from_slice(decoded.as_slice());
    Ok(out)
}

/// Canonical row-derived AAD inputs (Track 1 §4.2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvelopeAadInputs<'a> {
    pub kek_id: &'a str,
    pub organization_id: &'a str,
    pub kid: &'a str,
    pub algorithm: &'a str,
    pub key_purpose: &'a str,
}

/// Builds the exact Track 1 §4.2 Envelope v1 AAD from stored row fields.
#[must_use]
pub fn build_envelope_v1_aad(inputs: &EnvelopeAadInputs<'_>) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        ENVELOPE_V1_AAD_PREFIX.len()
            + 1
            + 6 * 4
            + ENVELOPE_V1_AEAD_NAME.len()
            + inputs.kek_id.len()
            + inputs.organization_id.len()
            + inputs.kid.len()
            + inputs.algorithm.len()
            + inputs.key_purpose.len(),
    );
    aad.extend_from_slice(ENVELOPE_V1_AAD_PREFIX);
    aad.push(ENVELOPE_V1_VERSION);
    for field in [
        ENVELOPE_V1_AEAD_NAME,
        inputs.kek_id,
        inputs.organization_id,
        inputs.kid,
        inputs.algorithm,
        inputs.key_purpose,
    ] {
        let len = u32::try_from(field.len()).unwrap_or(u32::MAX);
        aad.extend_from_slice(&len.to_be_bytes());
        aad.extend_from_slice(field.as_bytes());
    }
    aad
}

/// Parsed Envelope v1 parts after fixed-header and canonical `kek_id` checks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedEnvelopeV1 {
    pub kek_id: KekId,
    pub wrapped_seed: WrappedSeed,
}

/// Encodes the exact 99-byte Envelope v1 byte layout (Track 1 §4.2).
#[must_use]
pub fn encode_envelope_v1(kek_id: &KekId, wrapped_seed: &WrappedSeed) -> [u8; ENVELOPE_V1_BYTES] {
    let mut out = [0u8; ENVELOPE_V1_BYTES];
    let mut cursor = 0usize;
    let mut write_slice = |src: &[u8]| {
        if let Some(dest) = out.get_mut(cursor..cursor + src.len()) {
            dest.copy_from_slice(src);
        }
        cursor += src.len();
    };
    write_slice(&[
        ENVELOPE_V1_VERSION,
        ENVELOPE_V1_AEAD_AES_256_GCM,
        u8::try_from(ENVELOPE_V1_KEK_ID_BYTES).unwrap_or(36),
    ]);
    write_slice(kek_id.as_bytes());
    write_slice(wrapped_seed.nonce());
    write_slice(wrapped_seed.ciphertext_and_tag());
    out
}

/// Ordered boundary stages visited during §4.3 unwrap (for F9 ordered proof).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnwrapBoundaryStage {
    RowScopeChecked,
    LengthChecked,
    FixedHeaderChecked,
    HeaderKekIdParsed,
    RowKekIdMatched,
    AadBuilt,
    KekLookupAttempted,
    AeadOpened,
    KeyDerived,
    PublicKeyCompared,
}

/// Refusal reasons from §4.3 seal/unwrap operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum EnvelopeCustodyError {
    #[error("stored signing key failed integrity, header, AAD, or public-key verification")]
    SigningKeyTampered,
    #[error("required KEK is missing or unavailable in the runtime KEK document")]
    KekUnavailable,
    #[error("host cryptographic operation failed")]
    CryptoFailure,
}

/// Parses Envelope v1 bytes enforcing exact length 99, fixed header bytes, and
/// canonical lowercase UUIDv7 `kek_id` (Track 1 §4.3 steps 2 and 2a).
pub fn parse_envelope_v1_with_trace(
    bytes: &[u8],
    on_stage: &mut dyn FnMut(UnwrapBoundaryStage),
) -> Result<ParsedEnvelopeV1, EnvelopeCustodyError> {
    if bytes.len() != ENVELOPE_V1_BYTES {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    on_stage(UnwrapBoundaryStage::LengthChecked);

    let (Some(&version), Some(&aead), Some(&kek_id_len)) =
        (bytes.first(), bytes.get(1), bytes.get(2))
    else {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    };
    if version != ENVELOPE_V1_VERSION
        || aead != ENVELOPE_V1_AEAD_AES_256_GCM
        || usize::from(kek_id_len) != ENVELOPE_V1_KEK_ID_BYTES
    {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    on_stage(UnwrapBoundaryStage::FixedHeaderChecked);

    let header_end = 3 + ENVELOPE_V1_KEK_ID_BYTES;
    let nonce_end = header_end + AES_256_GCM_NONCE_BYTES;
    let (Some(kek_id_slice), Some(nonce_slice), Some(ct_slice)) = (
        bytes.get(3..header_end),
        bytes.get(header_end..nonce_end),
        bytes.get(nonce_end..ENVELOPE_V1_BYTES),
    ) else {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    };
    let kek_id =
        KekId::parse_bytes(kek_id_slice).map_err(|_| EnvelopeCustodyError::SigningKeyTampered)?;
    on_stage(UnwrapBoundaryStage::HeaderKekIdParsed);

    let nonce: [u8; AES_256_GCM_NONCE_BYTES] = nonce_slice
        .try_into()
        .map_err(|_| EnvelopeCustodyError::SigningKeyTampered)?;
    let ciphertext_and_tag: [u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES] = ct_slice
        .try_into()
        .map_err(|_| EnvelopeCustodyError::SigningKeyTampered)?;

    Ok(ParsedEnvelopeV1 {
        kek_id,
        wrapped_seed: WrappedSeed::from_parts(nonce, ciphertext_and_tag),
    })
}

/// The only type Central persistence writers accept for `wrapped_seed` (Track 1 §4.3).
/// Cannot be constructed from plaintext bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedSigningSeed {
    envelope: [u8; ENVELOPE_V1_BYTES],
    kek_id: KekId,
    kek_generation: u32,
    public_key: Box<MlDsa65PublicKey>,
}

impl SealedSigningSeed {
    #[must_use]
    pub const fn envelope_bytes(&self) -> &[u8; ENVELOPE_V1_BYTES] {
        &self.envelope
    }

    #[must_use]
    pub fn kek_id(&self) -> &KekId {
        &self.kek_id
    }

    #[must_use]
    pub const fn kek_generation(&self) -> u32 {
        self.kek_generation
    }

    #[must_use]
    pub fn derived_public_key(&self) -> &MlDsa65PublicKey {
        &self.public_key
    }
}

/// Seals a freshly derived ML-DSA-65 seed under `keks.write_kek()` using the
/// host CSPRNG nonce and row-derived AAD (Track 1 §4.3).
pub async fn seal_signing_seed<S, W>(
    signing: &S,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    kid: &str,
    seed: &MlDsa65Seed,
) -> Result<SealedSigningSeed, EnvelopeCustodyError>
where
    S: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
{
    if !canonical_uuid_v7(kid) {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    let derived = signing
        .ml_dsa_65_signing_key_from_seed(seed)
        .await
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    let public_key = Box::new(*derived.public_key());
    let write_kek = keks.write_kek();
    let kek_handle = key_wrap
        .import_kek(write_kek.material())
        .await
        .map_err(|_| EnvelopeCustodyError::KekUnavailable)?;
    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: write_kek.kek_id().as_str(),
        organization_id: organization_id.as_str(),
        kid,
        algorithm: TICKET_KEY_ALGORITHM,
        key_purpose: TICKET_KEY_PURPOSE,
    });
    let wrapped = key_wrap
        .seal_seed(&kek_handle, seed, &aad)
        .await
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    let envelope = encode_envelope_v1(write_kek.kek_id(), &wrapped);
    Ok(SealedSigningSeed {
        envelope,
        kek_id: write_kek.kek_id().clone(),
        kek_generation: write_kek.generation(),
        public_key,
    })
}

/// Test-only fixed-nonce seal for the agreed 99-byte Envelope v1 vector.
#[cfg(feature = "test-support")]
pub async fn seal_signing_seed_with_fixed_nonce<S, W>(
    signing: &S,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    kid: &str,
    seed: &MlDsa65Seed,
    nonce: [u8; AES_256_GCM_NONCE_BYTES],
) -> Result<SealedSigningSeed, EnvelopeCustodyError>
where
    S: MlDsa65Signing,
    W: fleet_runtime_ports::Aes256GcmKeyWrapFixedNonce,
{
    if !canonical_uuid_v7(kid) {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    let derived = signing
        .ml_dsa_65_signing_key_from_seed(seed)
        .await
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    let public_key = Box::new(*derived.public_key());
    let write_kek = keks.write_kek();
    let kek_handle = key_wrap
        .import_kek(write_kek.material())
        .await
        .map_err(|_| EnvelopeCustodyError::KekUnavailable)?;
    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: write_kek.kek_id().as_str(),
        organization_id: organization_id.as_str(),
        kid,
        algorithm: TICKET_KEY_ALGORITHM,
        key_purpose: TICKET_KEY_PURPOSE,
    });
    let wrapped = key_wrap
        .seal_seed_with_fixed_nonce(&kek_handle, seed, nonce, &aad)
        .await
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    let envelope = encode_envelope_v1(write_kek.kek_id(), &wrapped);
    Ok(SealedSigningSeed {
        envelope,
        kek_id: write_kek.kek_id().clone(),
        kek_generation: write_kek.generation(),
        public_key,
    })
}

/// Stored row fields needed for Track 1 §4.3 unwrap-and-derive.
#[derive(Clone, Debug)]
pub struct StoredTicketKeyRow<'a> {
    pub kid: &'a str,
    pub organization_id: &'a str,
    pub key_purpose: &'a str,
    pub algorithm: &'a str,
    pub public_key: &'a [u8],
    pub wrapped_seed: &'a [u8],
    pub kek_id: &'a str,
}

/// A validated signing key and derived public key produced solely by §4.3
/// unwrap-and-derive (Track 1 §4.4).
pub struct ValidatedUnwrappedKey<K: MlDsa65SigningKey> {
    kid: String,
    public_key: Box<MlDsa65PublicKey>,
    signing_key: K,
}

impl<K: MlDsa65SigningKey> ValidatedUnwrappedKey<K> {
    #[must_use]
    pub fn kid(&self) -> &str {
        &self.kid
    }

    #[must_use]
    pub fn derived_public_key(&self) -> &MlDsa65PublicKey {
        &self.public_key
    }

    #[must_use]
    pub fn signing_key(&self) -> &K {
        &self.signing_key
    }

    pub(crate) fn into_signing_key(self) -> K {
        self.signing_key
    }
}

impl<K: MlDsa65SigningKey> fmt::Debug for ValidatedUnwrappedKey<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedUnwrappedKey")
            .field("kid", &self.kid)
            .field("public_key_bytes", &self.public_key.len())
            .finish()
    }
}

/// Runs Track 1 §4.3 unwrap-and-derive in exact order (steps 1 -> 8), returning
/// both the validated signing handle and the unwrapped seed (used only inside
/// Central re-wrap so the seed can be re-sealed and immediately zeroized).
pub(crate) async fn unwrap_and_derive_with_seed<S, W>(
    signing: &S,
    key_wrap: &W,
    keks: &KekDocument,
    expected_org: &OrganizationId,
    row: &StoredTicketKeyRow<'_>,
    on_stage: &mut (dyn FnMut(UnwrapBoundaryStage) + Send),
) -> Result<(ValidatedUnwrappedKey<S::SigningKey>, MlDsa65Seed), EnvelopeCustodyError>
where
    S: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
{
    // Step 1: owning org, purpose, algorithm, canonical kid & stored pk length.
    if row.organization_id != expected_org.as_str()
        || row.key_purpose != TICKET_KEY_PURPOSE
        || row.algorithm != TICKET_KEY_ALGORITHM
        || !canonical_uuid_v7(row.kid)
        || row.public_key.len() != ML_DSA_65_PUBLIC_KEY_BYTES
    {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    on_stage(UnwrapBoundaryStage::RowScopeChecked);

    // Steps 2 and 2a: exact length 99, fixed header bytes, canonical header kek_id.
    let parsed = parse_envelope_v1_with_trace(row.wrapped_seed, on_stage)?;

    // Step 3: header kek_id == row kek_id (before AAD build or KEK lookup).
    let row_kek_id =
        KekId::parse(row.kek_id).map_err(|_| EnvelopeCustodyError::SigningKeyTampered)?;
    if parsed.kek_id != row_kek_id {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }
    on_stage(UnwrapBoundaryStage::RowKekIdMatched);

    // Build constant v1 AAD from the stored row fields ONLY after steps 1-3 pass.
    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: row.kek_id,
        organization_id: row.organization_id,
        kid: row.kid,
        algorithm: row.algorithm,
        key_purpose: row.key_purpose,
    });
    on_stage(UnwrapBoundaryStage::AadBuilt);

    // Step 4: select the KEK.
    on_stage(UnwrapBoundaryStage::KekLookupAttempted);
    let kek_entry = keks
        .get(&row_kek_id)
        .ok_or(EnvelopeCustodyError::KekUnavailable)?;
    let kek_handle = key_wrap
        .import_kek(kek_entry.material())
        .await
        .map_err(|_| EnvelopeCustodyError::KekUnavailable)?;

    // Steps 5 & 6: open with row-built AAD; MlDsa65Seed enforces exact 32-byte length.
    let seed = key_wrap
        .open_seed(&kek_handle, &parsed.wrapped_seed, &aad)
        .await
        .map_err(|failure| match failure {
            KeyWrapFailure::Unauthenticated => EnvelopeCustodyError::SigningKeyTampered,
            KeyWrapFailure::UnsupportedKey => EnvelopeCustodyError::KekUnavailable,
            KeyWrapFailure::RandomnessUnavailable | KeyWrapFailure::Crypto => {
                EnvelopeCustodyError::CryptoFailure
            }
        })?;
    on_stage(UnwrapBoundaryStage::AeadOpened);

    // Step 7: derive keypair.
    let signing_key = signing
        .ml_dsa_65_signing_key_from_seed(&seed)
        .await
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    on_stage(UnwrapBoundaryStage::KeyDerived);

    // Step 8: constant-time compare derived public key with stored row public_key.
    let derived_pk = Box::new(*signing_key.public_key());
    let stored_pk: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES] = row
        .public_key
        .try_into()
        .map_err(|_| EnvelopeCustodyError::SigningKeyTampered)?;
    let matches = constant_time_eq_1952(&derived_pk, stored_pk);
    on_stage(UnwrapBoundaryStage::PublicKeyCompared);
    if !matches {
        return Err(EnvelopeCustodyError::SigningKeyTampered);
    }

    Ok((
        ValidatedUnwrappedKey {
            kid: row.kid.to_owned(),
            public_key: derived_pk,
            signing_key,
        },
        seed,
    ))
}

/// Runs Track 1 §4.3 unwrap-and-derive in exact order, zeroizing the seed on return.
pub async fn unwrap_and_derive_signing_key<S, W>(
    signing: &S,
    key_wrap: &W,
    keks: &KekDocument,
    expected_org: &OrganizationId,
    row: &StoredTicketKeyRow<'_>,
) -> Result<ValidatedUnwrappedKey<S::SigningKey>, EnvelopeCustodyError>
where
    S: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
{
    let mut noop = |_stage: UnwrapBoundaryStage| {};
    let (validated, _seed) =
        unwrap_and_derive_with_seed(signing, key_wrap, keks, expected_org, row, &mut noop).await?;
    Ok(validated)
}

/// Runs Track 1 §4.3 unwrap-and-derive while recording every boundary stage
/// reached (F9 ordered-boundary proof).
pub async fn unwrap_and_derive_signing_key_with_trace<S, W>(
    signing: &S,
    key_wrap: &W,
    keks: &KekDocument,
    expected_org: &OrganizationId,
    row: &StoredTicketKeyRow<'_>,
    on_stage: &mut (dyn FnMut(UnwrapBoundaryStage) + Send),
) -> Result<ValidatedUnwrappedKey<S::SigningKey>, EnvelopeCustodyError>
where
    S: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
{
    let (validated, _seed) =
        unwrap_and_derive_with_seed(signing, key_wrap, keks, expected_org, row, on_stage).await?;
    Ok(validated)
}

fn constant_time_eq_1952(
    left: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
    right: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
) -> bool {
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
#[path = "ticket_key_envelope_test.rs"]
mod tests;
