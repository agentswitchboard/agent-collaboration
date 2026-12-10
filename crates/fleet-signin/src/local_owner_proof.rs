//! The local owner proof (`pq-cryptography/R10`, `D4`; PQ Track 1 v5 §6): a 60-second
//! HMAC-SHA512 token the Host issues only to its own OS user over the peer-checked operator
//! socket, and the Router's session endpoint verifies in process.
//!
//! One [`LocalOwnerProofAuthority`] holds a 64-byte key drawn from the CSPRNG when it is made
//! and again at every [`LocalOwnerProofAuthority::rotate`]; the key is never derived, never
//! persisted and never handed out. It gives a distinct [`LocalOwnerProofIssuer`] and
//! [`LocalOwnerProofVerifier`]. Issuing and verifying take the key's read lock and rotation
//! its write lock, so a proof issued before a rotation is refused by every check after it.
//!
//! The transcript is normative, so two implementations agree byte for byte:
//!
//! - payload (69 bytes, big-endian): `version u8 = 0x01 ‖ machine_id [16] ‖ os_uid u32 ‖
//!   enrolled_owner_person_id [16] ‖ issued_at_ms u64 ‖ expires_at_ms u64 ‖ proof_id [16]`;
//! - tag (64 bytes, never truncated): `HMAC-SHA512(key, "switchboard/local-owner-proof/v1\0" ‖
//!   payload)`;
//! - token (184 ASCII characters): `"lop1." ‖ b64url(payload) ‖ "." ‖ b64url(tag)`, canonical
//!   unpadded base64url.
//!
//! Verification checks the public shape first, then the tag in constant time, and only then
//! reads a claim. Time is the caller's injected clock, passed in as UTC milliseconds.

use std::sync::{Arc, PoisonError, RwLock};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac as _};
use sha2::Sha512;
use uuid::{Uuid, Variant};
use workspace_ids::{MachineId, PersonId};
use zeroize::Zeroizing;

/// The key length: SHA-512's output length, as RFC 2104 §3 advises (`D4`).
pub const LOCAL_OWNER_PROOF_KEY_BYTES: usize = 64;
/// The longest a proof lives.
pub const LOCAL_OWNER_PROOF_TTL_MS: u64 = 60_000;
/// The encoded payload length.
pub const LOCAL_OWNER_PROOF_PAYLOAD_BYTES: usize = 69;
/// The untruncated HMAC-SHA512 tag length.
pub const LOCAL_OWNER_PROOF_TAG_BYTES: usize = 64;
/// The token length in ASCII characters.
pub const LOCAL_OWNER_PROOF_TOKEN_CHARS: usize = 184;

const TOKEN_PREFIX: &str = "lop1.";
const TRANSCRIPT_DOMAIN: &[u8] = b"switchboard/local-owner-proof/v1\0";
const PAYLOAD_VERSION: u8 = 0x01;
/// SHA-512's block length, the HMAC key length the infallible constructor takes.
const SHA512_BLOCK_BYTES: usize = 128;

type ProofKey = Zeroizing<[u8; LOCAL_OWNER_PROOF_KEY_BYTES]>;
type HmacSha512 = Hmac<Sha512>;

/// The operating system's random source could not give a key or an id.
#[derive(Debug, thiserror::Error)]
#[error("the CSPRNG could not supply local owner proof randomness: {0}")]
pub struct LocalOwnerProofRandomnessError(String);

/// Why a presented proof is refused. Every variant is refused alike by the endpoint; the
/// variants name which check stopped it, for tests and diagnostics only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LocalOwnerProofRefusal {
    #[error("the token does not start with lop1.")]
    MissingPrefix,
    #[error("the token does not have exactly two segments after its prefix")]
    SegmentCount,
    #[error("a segment is not canonical unpadded base64url")]
    NotCanonicalBase64,
    #[error("a segment does not decode to its exact length")]
    WrongLength,
    #[error("the tag does not match this Router run's key")]
    TagMismatch,
    #[error("the payload version is not served")]
    UnsupportedVersion,
    #[error("the proof names another machine")]
    WrongMachine,
    #[error("the proof names another OS user")]
    WrongOsUser,
    #[error("an identifier in the proof is not a canonical UUIDv7")]
    NotUuidV7,
    #[error("the proof's lifetime is empty or longer than 60 seconds")]
    InvalidLifetime,
    #[error("the proof has expired")]
    Expired,
}

/// The claims of a proof whose tag and claims passed every check.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedLocalOwnerProof {
    pub machine_id: MachineId,
    pub os_uid: u32,
    pub enrolled_owner_person_id: PersonId,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    /// For correlation only; the 60-second replay window is accepted (§6).
    pub proof_id: Uuid,
}

/// The claims a proof carries, in transcript order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProofClaims {
    version: u8,
    machine_id: [u8; 16],
    os_uid: u32,
    enrolled_owner_person_id: [u8; 16],
    issued_at_ms: u64,
    expires_at_ms: u64,
    proof_id: [u8; 16],
}

impl ProofClaims {
    fn to_payload(self) -> [u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES] {
        let mut payload = [0_u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES];
        let mut writer = PayloadWriter(&mut payload, 0);
        writer.put(&[self.version]);
        writer.put(&self.machine_id);
        writer.put(&self.os_uid.to_be_bytes());
        writer.put(&self.enrolled_owner_person_id);
        writer.put(&self.issued_at_ms.to_be_bytes());
        writer.put(&self.expires_at_ms.to_be_bytes());
        writer.put(&self.proof_id);
        payload
    }

    fn from_payload(payload: &[u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES]) -> Self {
        let mut reader = PayloadReader(payload, 0);
        Self {
            version: reader.take::<1>()[0],
            machine_id: reader.take(),
            os_uid: u32::from_be_bytes(reader.take()),
            enrolled_owner_person_id: reader.take(),
            issued_at_ms: u64::from_be_bytes(reader.take()),
            expires_at_ms: u64::from_be_bytes(reader.take()),
            proof_id: reader.take(),
        }
    }
}

struct PayloadWriter<'payload>(&'payload mut [u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES], usize);

impl PayloadWriter<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let end = self.1 + bytes.len();
        if let Some(slot) = self.0.get_mut(self.1..end) {
            slot.copy_from_slice(bytes);
        }
        self.1 = end;
    }
}

struct PayloadReader<'payload>(&'payload [u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES], usize);

impl PayloadReader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut field = [0_u8; N];
        if let Some(bytes) = self.0.get(self.1..self.1 + N) {
            field.copy_from_slice(bytes);
        }
        self.1 += N;
        field
    }
}

/// The MAC keyed with `key` and fed the domain prefix. RFC 2104 pads a key shorter than the
/// hash's 128-byte block with zeros, so the block-sized padded key is the same HMAC key and the
/// infallible constructor applies; the known-answer test checks it against an independent
/// HMAC-SHA512.
fn keyed_mac(key: &[u8; LOCAL_OWNER_PROOF_KEY_BYTES]) -> HmacSha512 {
    let mut block_key = Zeroizing::new([0_u8; SHA512_BLOCK_BYTES]);
    if let Some(prefix) = block_key.get_mut(..LOCAL_OWNER_PROOF_KEY_BYTES) {
        prefix.copy_from_slice(key);
    }
    let mut mac = <HmacSha512 as hmac::digest::KeyInit>::new(
        hmac::digest::Key::<HmacSha512>::from_slice(block_key.as_slice()),
    );
    mac.update(TRANSCRIPT_DOMAIN);
    mac
}

/// The token for `claims` under `key`.
fn encode_token(key: &[u8; LOCAL_OWNER_PROOF_KEY_BYTES], claims: ProofClaims) -> String {
    let payload = claims.to_payload();
    let mut mac = keyed_mac(key);
    mac.update(&payload);
    let tag = mac.finalize().into_bytes();
    format!(
        "{TOKEN_PREFIX}{}.{}",
        URL_SAFE_NO_PAD.encode(payload),
        URL_SAFE_NO_PAD.encode(tag)
    )
}

/// Steps 1 to 5: the public shape, then the tag in constant time. No claim is read here.
fn authenticated_payload(
    key: &[u8; LOCAL_OWNER_PROOF_KEY_BYTES],
    token: &str,
) -> Result<[u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES], LocalOwnerProofRefusal> {
    let segments = token
        .strip_prefix(TOKEN_PREFIX)
        .ok_or(LocalOwnerProofRefusal::MissingPrefix)?;
    let mut parts = segments.split('.');
    let (Some(payload_text), Some(tag_text), None) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(LocalOwnerProofRefusal::SegmentCount);
    };
    let payload = decode_exact::<LOCAL_OWNER_PROOF_PAYLOAD_BYTES>(payload_text)?;
    let tag = decode_exact::<LOCAL_OWNER_PROOF_TAG_BYTES>(tag_text)?;
    let mut mac = keyed_mac(key);
    mac.update(&payload);
    mac.verify_slice(&tag)
        .map_err(|_| LocalOwnerProofRefusal::TagMismatch)?;
    Ok(payload)
}

/// Decodes one canonical unpadded base64url segment of exactly `N` bytes. The engine refuses
/// padding and non-zero trailing bits, so only the canonical text of the bytes decodes.
fn decode_exact<const N: usize>(text: &str) -> Result<[u8; N], LocalOwnerProofRefusal> {
    let bytes = URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| LocalOwnerProofRefusal::NotCanonicalBase64)?;
    <[u8; N]>::try_from(bytes.as_slice()).map_err(|_| LocalOwnerProofRefusal::WrongLength)
}

/// Step 6: the claims of an authenticated payload, checked against this machine, the owner's
/// OS user and `now_ms`.
fn checked_claims(
    machine_id: &MachineId,
    owner_os_uid: u32,
    payload: &[u8; LOCAL_OWNER_PROOF_PAYLOAD_BYTES],
    now_ms: u64,
) -> Result<VerifiedLocalOwnerProof, LocalOwnerProofRefusal> {
    let claims = ProofClaims::from_payload(payload);
    if claims.version != PAYLOAD_VERSION {
        return Err(LocalOwnerProofRefusal::UnsupportedVersion);
    }
    if claims.machine_id != id_bytes(machine_id.as_str()) {
        return Err(LocalOwnerProofRefusal::WrongMachine);
    }
    if claims.os_uid != owner_os_uid {
        return Err(LocalOwnerProofRefusal::WrongOsUser);
    }
    let proof_id = uuid_v7(claims.proof_id).ok_or(LocalOwnerProofRefusal::NotUuidV7)?;
    let enrolled_owner_person_id = uuid_v7(claims.enrolled_owner_person_id)
        .and_then(|person| PersonId::try_from(person.hyphenated().to_string()).ok())
        .ok_or(LocalOwnerProofRefusal::NotUuidV7)?;
    let lifetime = claims.expires_at_ms.checked_sub(claims.issued_at_ms);
    if !lifetime.is_some_and(|lifetime| lifetime > 0 && lifetime <= LOCAL_OWNER_PROOF_TTL_MS) {
        return Err(LocalOwnerProofRefusal::InvalidLifetime);
    }
    if now_ms >= claims.expires_at_ms {
        return Err(LocalOwnerProofRefusal::Expired);
    }
    Ok(VerifiedLocalOwnerProof {
        machine_id: machine_id.clone(),
        os_uid: claims.os_uid,
        enrolled_owner_person_id,
        issued_at_ms: claims.issued_at_ms,
        expires_at_ms: claims.expires_at_ms,
        proof_id,
    })
}

fn uuid_v7(bytes: [u8; 16]) -> Option<Uuid> {
    let id = Uuid::from_bytes(bytes);
    (id.get_version_num() == 7 && id.get_variant() == Variant::RFC4122).then_some(id)
}

/// A workspace identifier's 16 bytes; the identifier types already hold canonical UUIDv7 text.
fn id_bytes(text: &str) -> [u8; 16] {
    Uuid::parse_str(text).map_or([0; 16], |id| id.into_bytes())
}

fn fresh_key() -> Result<ProofKey, LocalOwnerProofRandomnessError> {
    let mut key = Zeroizing::new([0_u8; LOCAL_OWNER_PROOF_KEY_BYTES]);
    getrandom::fill(key.as_mut_slice())
        .map_err(|error| LocalOwnerProofRandomnessError(error.to_string()))?;
    Ok(key)
}

struct AuthorityState {
    key: RwLock<ProofKey>,
    /// The Mac owner's OS user, the only peer the operator socket issues proofs to.
    owner_os_uid: u32,
}

impl AuthorityState {
    fn key(&self) -> std::sync::RwLockReadGuard<'_, ProofKey> {
        self.key.read().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The Host's one owner of the proof key. It hands out an issuer and a verifier and rotates the
/// key; nothing reads the key out of it.
pub struct LocalOwnerProofAuthority {
    state: Arc<AuthorityState>,
}

impl LocalOwnerProofAuthority {
    /// An authority for proofs to the owner's OS user `owner_os_uid`, with a fresh key from the
    /// CSPRNG. It is made when the Host starts, before the Mac may be enrolled: each proof
    /// names the machine it is for when it is issued, and is checked against the machine the
    /// verifier reads for.
    ///
    /// # Errors
    ///
    /// The CSPRNG gave no key.
    pub fn new(owner_os_uid: u32) -> Result<Self, LocalOwnerProofRandomnessError> {
        Ok(Self::with_key(owner_os_uid, fresh_key()?))
    }

    fn with_key(owner_os_uid: u32, key: ProofKey) -> Self {
        Self {
            state: Arc::new(AuthorityState {
                key: RwLock::new(key),
                owner_os_uid,
            }),
        }
    }

    /// Replaces the key with a fresh one, under the write lock: every proof issued before this
    /// returns is refused by every verification after it.
    ///
    /// # Errors
    ///
    /// The CSPRNG gave no key; the old key then stays in place.
    pub fn rotate(&self) -> Result<(), LocalOwnerProofRandomnessError> {
        let fresh = fresh_key()?;
        *self
            .state
            .key
            .write()
            .unwrap_or_else(PoisonError::into_inner) = fresh;
        Ok(())
    }

    /// The handle the operator socket's peer-checked handler issues proofs with.
    #[must_use]
    pub fn issuer(&self) -> LocalOwnerProofIssuer {
        LocalOwnerProofIssuer {
            state: Arc::clone(&self.state),
        }
    }

    /// The handle the session endpoint verifies proofs with.
    #[must_use]
    pub fn verifier(&self) -> LocalOwnerProofVerifier {
        LocalOwnerProofVerifier {
            state: Arc::clone(&self.state),
        }
    }
}

/// Issues proofs under the authority's current key. Holds no key accessor.
#[derive(Clone)]
pub struct LocalOwnerProofIssuer {
    state: Arc<AuthorityState>,
}

impl LocalOwnerProofIssuer {
    /// A proof for `enrolled_owner_person_id` on the enrolled machine `machine_id`, issued at
    /// `now_ms` and living 60 seconds. The caller has already checked that the peer is this
    /// Mac's owner OS user and that the Mac is enrolled as `machine_id`.
    ///
    /// # Errors
    ///
    /// The CSPRNG gave no randomness for the proof id.
    pub fn issue(
        &self,
        machine_id: &MachineId,
        enrolled_owner_person_id: &PersonId,
        now_ms: u64,
    ) -> Result<String, LocalOwnerProofRandomnessError> {
        let mut random = [0_u8; 10];
        getrandom::fill(&mut random)
            .map_err(|error| LocalOwnerProofRandomnessError(error.to_string()))?;
        let proof_id = uuid::Builder::from_unix_timestamp_millis(now_ms, &random).into_uuid();
        let claims = ProofClaims {
            version: PAYLOAD_VERSION,
            machine_id: id_bytes(machine_id.as_str()),
            os_uid: self.state.owner_os_uid,
            enrolled_owner_person_id: id_bytes(enrolled_owner_person_id.as_str()),
            issued_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(LOCAL_OWNER_PROOF_TTL_MS),
            proof_id: proof_id.into_bytes(),
        };
        Ok(encode_token(&self.state.key(), claims))
    }

    /// [`Self::issue`], answered with the instant the proof stops being accepted, as the
    /// owner's `host.sock` request returns it.
    ///
    /// # Errors
    ///
    /// The CSPRNG gave no randomness for the proof id.
    pub fn issue_proof(
        &self,
        machine_id: &MachineId,
        enrolled_owner_person_id: &PersonId,
        now_ms: u64,
    ) -> Result<IssuedLocalOwnerProof, LocalOwnerProofRandomnessError> {
        Ok(IssuedLocalOwnerProof {
            token: self.issue(machine_id, enrolled_owner_person_id, now_ms)?,
            expires_at_ms: now_ms.saturating_add(LOCAL_OWNER_PROOF_TTL_MS),
        })
    }
}

/// A proof issued to the owner's OS user over `host.sock`: the `lop1.` token and the
/// millisecond instant it stops being accepted. The token is a credential, so it is never
/// printed.
#[derive(Clone, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssuedLocalOwnerProof {
    pub token: String,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for IssuedLocalOwnerProof {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedLocalOwnerProof")
            .field("token", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Verifies proofs under the authority's current key. Holds no key accessor.
#[derive(Clone)]
pub struct LocalOwnerProofVerifier {
    state: Arc<AuthorityState>,
}

impl LocalOwnerProofVerifier {
    /// The claims of `token` when it was issued under the current key for `machine_id` and the
    /// owner's OS user, and has not expired at `now_ms`.
    ///
    /// # Errors
    ///
    /// See [`LocalOwnerProofRefusal`].
    pub fn verify(
        &self,
        token: &str,
        machine_id: &MachineId,
        now_ms: u64,
    ) -> Result<VerifiedLocalOwnerProof, LocalOwnerProofRefusal> {
        let payload = authenticated_payload(&self.state.key(), token)?;
        checked_claims(machine_id, self.state.owner_os_uid, &payload, now_ms)
    }
}

#[cfg(test)]
#[path = "local_owner_proof_test.rs"]
mod tests;
