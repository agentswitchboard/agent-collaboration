//! Strict v1 ticket decoding, authority binding and signature verification seam
//! (Track 1 §1.2–§1.3).

use crate::identifiers::{
    MachineId, OrganizationId, PersonId, TicketId, TicketKeyId, WorkspaceId, WorkspacePermissions,
};
use crate::key_set::ValidatedTicketKeySet;
use crate::ticket::{
    CLOCK_SKEW_MS, FIXED_BODY_OVERHEAD_BYTES, FIXED_HEADER_BYTES, GRANT_WIRE_BYTES,
    MAX_SWITCHBOARD_TICKET_BYTES, MAX_TICKET_TTL_MS, MAX_WORKSPACE_GRANTS,
    MIN_DECODED_HEADER_BYTES, MIN_WORKSPACE_GRANTS, ML_DSA_65_PUBLIC_KEY_BYTES,
    ML_DSA_65_SIGNATURE_BYTES, TICKET_FORMAT_VERSION_V1, TICKET_V1_SIGNED_PREFIX, TicketAlgorithm,
    TicketBody, WorkspaceGrant,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

/// Read-only lookup of member persons whose floors the Router Machine Link
/// feed currently carries (Track 1 §1.3).
pub trait MemberPersonLookup: Sync {
    fn has_person_floors(&self, person_id: PersonId) -> bool;
}

impl MemberPersonLookup for BTreeSet<PersonId> {
    fn has_person_floors(&self, person_id: PersonId) -> bool {
        self.contains(&person_id)
    }
}

impl<V: Sync> MemberPersonLookup for BTreeMap<PersonId, V> {
    fn has_person_floors(&self, person_id: PersonId) -> bool {
        self.contains_key(&person_id)
    }
}

/// Person-binding rule for the authenticated feed the verifier serves under.
#[derive(Clone, Copy)]
pub enum AuthorityScope<'a> {
    /// Router Machine Link feed: accepts any member person the feed carries
    /// floors for; refuses absent persons with [`TicketVerificationError::UnknownPerson`].
    RouterMachineFeed {
        member_persons: &'a dyn MemberPersonLookup,
    },
    /// Daemon `SubscribeTicketAuthority` feed: accepts strictly the subscribed
    /// person; refuses any other person with [`TicketVerificationError::AuthorityMismatch`].
    DaemonSubscription { person_id: PersonId },
}

/// Authenticated feed authority against which a ticket is verified (Track 1 §1.3).
#[derive(Clone, Copy)]
pub struct AuthorityContext<'a> {
    pub organization_id: OrganizationId,
    pub target_machine_id: MachineId,
    pub scope: AuthorityScope<'a>,
    pub key_set: &'a ValidatedTicketKeySet,
}

impl<'a> AuthorityContext<'a> {
    #[must_use]
    pub fn for_router(
        organization_id: OrganizationId,
        target_machine_id: MachineId,
        member_persons: &'a dyn MemberPersonLookup,
        key_set: &'a ValidatedTicketKeySet,
    ) -> Self {
        Self {
            organization_id,
            target_machine_id,
            scope: AuthorityScope::RouterMachineFeed { member_persons },
            key_set,
        }
    }

    #[must_use]
    pub const fn for_daemon(
        organization_id: OrganizationId,
        person_id: PersonId,
        target_machine_id: MachineId,
        key_set: &'a ValidatedTicketKeySet,
    ) -> Self {
        Self {
            organization_id,
            target_machine_id,
            scope: AuthorityScope::DaemonSubscription { person_id },
            key_set,
        }
    }
}

/// Typed refusals returned by ticket decoding, authority binding and signature
/// completion. Structural errors intentionally do not leak which internal check
/// rejected the token (Track 1 §1.2 step 8).
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TicketVerificationError {
    #[error("encoded ticket exceeds the 16,384-byte cap")]
    TokenTooLarge,
    #[error("ticket failed v1 canonical decoding or structural validation")]
    MalformedTicket,
    #[error("ticket time window is invalid or outside the allowed skew")]
    InvalidTimeWindow,
    #[error("ticket does not match the authenticated authority context")]
    AuthorityMismatch,
    #[error("ticket person is absent from the Router machine feed")]
    UnknownPerson,
    #[error("ticket key id is not present in the applied key set")]
    UnknownKeyId,
    #[error("ticket key is not usable under the v1 downgrade fence")]
    KeyNotUsable,
    #[error("ticket ML-DSA-65 signature verification failed")]
    InvalidSignature,
}

/// Verdict supplied by the caller's empty-context ML-DSA-65 verification port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureCheckOutcome {
    Valid,
    Invalid,
}

/// A decoded, time-checked, authority-bound ticket awaiting cryptographic
/// signature verification by the caller's ML-DSA-65 port.
///
/// Claims are intentionally unreadable until [`Self::finish`] receives
/// [`SignatureCheckOutcome::Valid`].
#[derive(Debug)]
pub struct PendingTicketVerification {
    body: TicketBody,
    key_set_generation: u64,
    public_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>,
    signed_message: Vec<u8>,
    signature: Box<[u8; ML_DSA_65_SIGNATURE_BYTES]>,
}

impl PendingTicketVerification {
    #[must_use]
    pub fn public_key(&self) -> &[u8; ML_DSA_65_PUBLIC_KEY_BYTES] {
        &self.public_key
    }

    #[must_use]
    pub fn signed_message(&self) -> &[u8] {
        &self.signed_message
    }

    #[must_use]
    pub fn signature(&self) -> &[u8; ML_DSA_65_SIGNATURE_BYTES] {
        &self.signature
    }

    /// Completes verification with the caller's ML-DSA-65 verdict.
    pub fn finish(
        self,
        outcome: SignatureCheckOutcome,
    ) -> Result<VerifiedWorkspaceCapabilityTicket, TicketVerificationError> {
        match outcome {
            SignatureCheckOutcome::Valid => Ok(VerifiedWorkspaceCapabilityTicket {
                body: self.body,
                key_set_generation: self.key_set_generation,
            }),
            SignatureCheckOutcome::Invalid => Err(TicketVerificationError::InvalidSignature),
        }
    }
}

/// A workspace-capability ticket that passed §1.2 decoding, §1.3 authority
/// binding and ML-DSA-65 signature verification. Callers apply their feed's
/// fence checks against these claims before granting access.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedWorkspaceCapabilityTicket {
    body: TicketBody,
    key_set_generation: u64,
}

impl VerifiedWorkspaceCapabilityTicket {
    #[must_use]
    pub const fn body(&self) -> &TicketBody {
        &self.body
    }

    #[must_use]
    pub const fn key_set_generation(&self) -> u64 {
        self.key_set_generation
    }

    #[must_use]
    pub const fn kid(&self) -> TicketKeyId {
        self.body.kid()
    }

    #[must_use]
    pub const fn ticket_id(&self) -> TicketId {
        self.body.ticket_id()
    }

    #[must_use]
    pub const fn organization_id(&self) -> OrganizationId {
        self.body.organization_id()
    }

    #[must_use]
    pub const fn person_id(&self) -> PersonId {
        self.body.person_id()
    }

    #[must_use]
    pub const fn machine_id(&self) -> MachineId {
        self.body.machine_id()
    }

    #[must_use]
    pub const fn issued_at_ms(&self) -> u64 {
        self.body.issued_at_ms()
    }

    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.body.expires_at_ms()
    }

    #[must_use]
    pub const fn organization_revision(&self) -> i64 {
        self.body.organization_revision()
    }

    #[must_use]
    pub const fn person_revision(&self) -> i64 {
        self.body.person_revision()
    }

    #[must_use]
    pub fn grants(&self) -> &[WorkspaceGrant] {
        self.body.grants()
    }
}

/// Error returned by [`verify_ticket_with`], separating typed ticket refusals
/// from verifier-port failures.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TicketVerifyWithError<E> {
    #[error(transparent)]
    Refused(#[from] TicketVerificationError),
    #[error("signature verification port failed: {0}")]
    Verifier(E),
}

/// Runs Track 1 §1.2 steps 1–7 in exact order, followed by §1.3 authority
/// binding and key lookup, and returns a [`PendingTicketVerification`] for the
/// caller's ML-DSA-65 verification port.
pub fn prepare_ticket_verification(
    encoded_token: &[u8],
    authority: &AuthorityContext<'_>,
    now_ms: u64,
) -> Result<PendingTicketVerification, TicketVerificationError> {
    // Step 1: enforce the 16,384-byte encoded cap before decoding.
    if encoded_token.len() > MAX_SWITCHBOARD_TICKET_BYTES {
        return Err(TicketVerificationError::TokenTooLarge);
    }

    // Step 2: canonical unpadded base64url.
    let decoded = decode_canonical_base64url(encoded_token)?;

    // Step 3: minimum header length, workspace_count in 1..=160, and exact wire length.
    if decoded.len() < MIN_DECODED_HEADER_BYTES {
        return Err(TicketVerificationError::MalformedTicket);
    }
    let workspace_count = read_u16(&decoded, 114)?;
    let workspace_count_usize = usize::from(workspace_count);
    if !(MIN_WORKSPACE_GRANTS..=MAX_WORKSPACE_GRANTS).contains(&workspace_count_usize) {
        return Err(TicketVerificationError::MalformedTicket);
    }
    let body_len = FIXED_BODY_OVERHEAD_BYTES
        .checked_add(
            workspace_count_usize
                .checked_mul(GRANT_WIRE_BYTES)
                .ok_or(TicketVerificationError::MalformedTicket)?,
        )
        .ok_or(TicketVerificationError::MalformedTicket)?;
    let expected_total_len = body_len
        .checked_add(ML_DSA_65_SIGNATURE_BYTES)
        .ok_or(TicketVerificationError::MalformedTicket)?;
    if decoded.len() != expected_total_len {
        return Err(TicketVerificationError::MalformedTicket);
    }

    let (body_bytes, signature_bytes) = decoded
        .split_at_checked(body_len)
        .ok_or(TicketVerificationError::MalformedTicket)?;

    // Step 4: format_version == 1 and alg == 0x01.
    let format_version = read_u8(body_bytes, 0)?;
    let algorithm_byte = read_u8(body_bytes, 1)?;
    if format_version != TICKET_FORMAT_VERSION_V1 {
        return Err(TicketVerificationError::MalformedTicket);
    }
    let algorithm = TicketAlgorithm::from_wire_byte(algorithm_byte)
        .ok_or(TicketVerificationError::MalformedTicket)?;

    // Step 5: every id (header ids + every grant's workspace_id) passes UUIDv7 version & variant.
    let kid = TicketKeyId::from_bytes(read_array_16(body_bytes, 2)?)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    let ticket_id = TicketId::from_bytes(read_array_16(body_bytes, 18)?)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    let organization_id = OrganizationId::from_bytes(read_array_16(body_bytes, 34)?)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    let person_id = PersonId::from_bytes(read_array_16(body_bytes, 50)?)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    let machine_id = MachineId::from_bytes(read_array_16(body_bytes, 66)?)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;

    let mut workspace_ids = Vec::with_capacity(workspace_count_usize);
    for index in 0..workspace_count_usize {
        let offset = FIXED_HEADER_BYTES + index * GRANT_WIRE_BYTES;
        let workspace_id = WorkspaceId::from_bytes(read_array_16(body_bytes, offset)?)
            .map_err(|_| TicketVerificationError::MalformedTicket)?;
        workspace_ids.push(workspace_id);
    }

    // Step 6: grants strictly ascending (no duplicates), valid permissions, session_grant_count == 0.
    let mut grants = Vec::with_capacity(workspace_count_usize);
    let mut previous_workspace: Option<WorkspaceId> = None;
    for (index, workspace_id) in workspace_ids.into_iter().enumerate() {
        if let Some(previous) = previous_workspace
            && previous >= workspace_id
        {
            return Err(TicketVerificationError::MalformedTicket);
        }
        previous_workspace = Some(workspace_id);

        let offset = FIXED_HEADER_BYTES + index * GRANT_WIRE_BYTES;
        let raw_permissions = read_u8(body_bytes, offset + 16)?;
        let permissions = WorkspacePermissions::from_byte(raw_permissions)
            .map_err(|_| TicketVerificationError::MalformedTicket)?;
        let workspace_auth_epoch = read_u64(body_bytes, offset + 17)?;
        let allowance_generation = read_u64(body_bytes, offset + 25)?;
        grants.push(WorkspaceGrant {
            workspace_id,
            permissions,
            workspace_auth_epoch,
            allowance_generation,
        });
    }
    let session_grant_offset = FIXED_HEADER_BYTES + workspace_count_usize * GRANT_WIRE_BYTES;
    let session_grant_count = read_u16(body_bytes, session_grant_offset)?;
    if session_grant_count != 0 {
        return Err(TicketVerificationError::MalformedTicket);
    }

    // Step 7: checked-arithmetic time window validation with SKEW = 30 s, MAX_TICKET_TTL = 300 s.
    let issued_at_ms = read_u64(body_bytes, 82)?;
    let expires_at_ms = read_u64(body_bytes, 90)?;
    let organization_revision = read_i64(body_bytes, 98)?;
    let person_revision = read_i64(body_bytes, 106)?;
    validate_time_window(issued_at_ms, expires_at_ms, now_ms)?;

    // Step 8a: authority binding and key lookup (zero network fetch).
    if organization_id != authority.organization_id || machine_id != authority.target_machine_id {
        return Err(TicketVerificationError::AuthorityMismatch);
    }
    match authority.scope {
        AuthorityScope::RouterMachineFeed { member_persons } => {
            if !member_persons.has_person_floors(person_id) {
                return Err(TicketVerificationError::UnknownPerson);
            }
        }
        AuthorityScope::DaemonSubscription {
            person_id: expected_person,
        } => {
            if person_id != expected_person {
                return Err(TicketVerificationError::AuthorityMismatch);
            }
        }
    }

    let key = authority
        .key_set
        .get(kid)
        .ok_or(TicketVerificationError::UnknownKeyId)?;
    if !key.is_usable_for_ticket(algorithm) {
        return Err(TicketVerificationError::KeyNotUsable);
    }

    let signature: Box<[u8; ML_DSA_65_SIGNATURE_BYTES]> = signature_bytes
        .to_vec()
        .into_boxed_slice()
        .try_into()
        .map_err(|_| TicketVerificationError::MalformedTicket)?;

    let mut signed_message = Vec::with_capacity(TICKET_V1_SIGNED_PREFIX.len() + body_bytes.len());
    signed_message.extend_from_slice(TICKET_V1_SIGNED_PREFIX);
    signed_message.extend_from_slice(body_bytes);

    let body = TicketBody::from_verified_parts(
        algorithm,
        kid,
        ticket_id,
        organization_id,
        person_id,
        machine_id,
        issued_at_ms,
        expires_at_ms,
        organization_revision,
        person_revision,
        grants,
    );

    Ok(PendingTicketVerification {
        body,
        key_set_generation: authority.key_set.generation(),
        public_key: Box::new(*key.public_key()),
        signed_message,
        signature,
    })
}

/// Decodes, binds authority, and completes signature verification using the
/// caller-supplied empty-context ML-DSA-65 verifier closure.
///
/// The closure is never invoked when any decoding, time, authority or key-set
/// check fails.
pub async fn verify_ticket_with<F, Fut, E>(
    encoded_token: &[u8],
    authority: &AuthorityContext<'_>,
    now_ms: u64,
    verify_signature: F,
) -> Result<VerifiedWorkspaceCapabilityTicket, TicketVerifyWithError<E>>
where
    F: FnOnce(&[u8; ML_DSA_65_PUBLIC_KEY_BYTES], &[u8], &[u8; ML_DSA_65_SIGNATURE_BYTES]) -> Fut,
    Fut: Future<Output = Result<SignatureCheckOutcome, E>>,
{
    let pending = prepare_ticket_verification(encoded_token, authority, now_ms)?;
    let outcome = verify_signature(
        pending.public_key(),
        pending.signed_message(),
        pending.signature(),
    )
    .await
    .map_err(TicketVerifyWithError::Verifier)?;
    pending
        .finish(outcome)
        .map_err(TicketVerifyWithError::Refused)
}

fn decode_canonical_base64url(encoded: &[u8]) -> Result<Vec<u8>, TicketVerificationError> {
    if encoded.is_empty() || encoded.len() % 4 == 1 {
        return Err(TicketVerificationError::MalformedTicket);
    }
    if !encoded.iter().all(|byte| is_base64url_byte(*byte)) {
        return Err(TicketVerificationError::MalformedTicket);
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    // Explicitly reject anything a canonical re-encode would change (Track 1 §1.2 step 2).
    if URL_SAFE_NO_PAD.encode(&decoded).as_bytes() != encoded {
        return Err(TicketVerificationError::MalformedTicket);
    }
    Ok(decoded)
}

const fn is_base64url_byte(byte: u8) -> bool {
    matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_')
}

fn validate_time_window(
    issued_at_ms: u64,
    expires_at_ms: u64,
    now_ms: u64,
) -> Result<(), TicketVerificationError> {
    let ttl_ms = expires_at_ms
        .checked_sub(issued_at_ms)
        .ok_or(TicketVerificationError::InvalidTimeWindow)?;
    if ttl_ms == 0 || ttl_ms > MAX_TICKET_TTL_MS {
        return Err(TicketVerificationError::InvalidTimeWindow);
    }
    let max_issued_at = now_ms
        .checked_add(CLOCK_SKEW_MS)
        .ok_or(TicketVerificationError::InvalidTimeWindow)?;
    if issued_at_ms > max_issued_at {
        return Err(TicketVerificationError::InvalidTimeWindow);
    }
    let max_valid_now = expires_at_ms
        .checked_add(CLOCK_SKEW_MS)
        .ok_or(TicketVerificationError::InvalidTimeWindow)?;
    if now_ms >= max_valid_now {
        return Err(TicketVerificationError::InvalidTimeWindow);
    }
    Ok(())
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8, TicketVerificationError> {
    bytes
        .get(offset)
        .copied()
        .ok_or(TicketVerificationError::MalformedTicket)
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, TicketVerificationError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(TicketVerificationError::MalformedTicket)?;
    let array: [u8; 2] = slice
        .try_into()
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    Ok(u16::from_be_bytes(array))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, TicketVerificationError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or(TicketVerificationError::MalformedTicket)?;
    let array: [u8; 8] = slice
        .try_into()
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    Ok(u64::from_be_bytes(array))
}

fn read_i64(bytes: &[u8], offset: usize) -> Result<i64, TicketVerificationError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or(TicketVerificationError::MalformedTicket)?;
    let array: [u8; 8] = slice
        .try_into()
        .map_err(|_| TicketVerificationError::MalformedTicket)?;
    Ok(i64::from_be_bytes(array))
}

fn read_array_16(bytes: &[u8], offset: usize) -> Result<[u8; 16], TicketVerificationError> {
    let slice = bytes
        .get(offset..offset + 16)
        .ok_or(TicketVerificationError::MalformedTicket)?;
    slice
        .try_into()
        .map_err(|_| TicketVerificationError::MalformedTicket)
}

#[cfg(test)]
#[path = "verify_test.rs"]
mod tests;
