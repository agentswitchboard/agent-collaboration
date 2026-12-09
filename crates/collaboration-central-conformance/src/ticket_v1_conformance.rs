//! Shared dual-host V1 ticket codec and verifier conformance suite (pq/DEL-01,
//! step 7). Both Tokio (`NativeMlDsa65`) and compiled Cloudflare (`WorkerMlDsa65`)
//! run this exact suite against their real ML-DSA-65 adapters.

use crate::crypto_port_known_answers::CryptoCaseOutcome;
use crate::crypto_port_vectors as vectors;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fleet_runtime_ports::{
    MlDsa65Seed, MlDsa65Signing, MlDsa65Verification, SignatureValidity, VerifyFailure,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_capability_ticket::{
    AuthorityContext, CLOCK_SKEW_MS, KeyAlgorithm, KeyPurpose, KeyState, KeyValidationStatus,
    MAX_SWITCHBOARD_TICKET_BYTES, MAX_TICKET_TTL_MS, ML_DSA_65_PUBLIC_KEY_BYTES, MachineId,
    OrganizationId, PersonId, SignatureCheckOutcome, TicketBody, TicketId, TicketKeyEntry,
    TicketKeyId, TicketKeySetError, TicketVerificationError, TicketVerifyWithError,
    ValidatedTicketKeySet, VerifiedWorkspaceCapabilityTicket, WorkspaceGrant, WorkspaceId,
    WorkspacePermissions, prepare_ticket_verification,
};
use zeroize::Zeroizing;

const FIXED_ISSUED_AT_MS: u64 = 1_800_000_000_000;
const FIXED_EXPIRES_AT_MS: u64 = FIXED_ISSUED_AT_MS + 300_000;
const FIXED_NOW_MS: u64 = FIXED_ISSUED_AT_MS + 10_000;

const ENCODER_MATCHES_FIXTURE: &str = "ticket-v1.encoder-matches-independent-node-fixture";
const VERIFIES_PINNED_TOKEN: &str =
    "ticket-v1.verifies-independent-pinned-token-on-router-and-daemon";
const HOST_SIGNED_TOKEN_VERIFIES: &str =
    "ticket-v1.host-signed-token-verifies-through-shared-verifier";
const SINGLE_RULE_VIOLATIONS: &str =
    "ticket-v1.single-rule-decoding-violations-refused-before-verify";
const AUTHORITY_BINDING: &str =
    "ticket-v1.authority-binding-varies-org-person-machine-independently";
const KEY_SET_AND_FENCE: &str = "ticket-v1.key-set-validation-unknown-kid-and-downgrade-fence";
const REFUSES_TAMPERED_SIGNATURE: &str =
    "ticket-v1.refuses-tampered-signature-with-one-verify-call";

pub const TICKET_V1_CONFORMANCE_CASES: &[&str] = &[
    ENCODER_MATCHES_FIXTURE,
    VERIFIES_PINNED_TOKEN,
    HOST_SIGNED_TOKEN_VERIFIES,
    SINGLE_RULE_VIOLATIONS,
    AUTHORITY_BINDING,
    KEY_SET_AND_FENCE,
    REFUSES_TAMPERED_SIGNATURE,
];

fn pinned_kid() -> Result<TicketKeyId, String> {
    "01a25700-0000-7000-8000-000000000001"
        .parse()
        .map_err(|err| format!("pinned kid: {err}"))
}

fn pinned_ticket_id() -> Result<TicketId, String> {
    "01a25700-0000-7000-8000-000000000002"
        .parse()
        .map_err(|err| format!("pinned ticket id: {err}"))
}

fn pinned_org() -> Result<OrganizationId, String> {
    "01a25700-0000-7000-8000-000000000003"
        .parse()
        .map_err(|err| format!("pinned org: {err}"))
}

fn pinned_person() -> Result<PersonId, String> {
    "01a25700-0000-7000-8000-000000000004"
        .parse()
        .map_err(|err| format!("pinned person: {err}"))
}

fn other_person() -> Result<PersonId, String> {
    "01a25700-0000-7000-8000-0000000000f4"
        .parse()
        .map_err(|err| format!("other person: {err}"))
}

fn pinned_machine() -> Result<MachineId, String> {
    "01a25700-0000-7000-8000-000000000005"
        .parse()
        .map_err(|err| format!("pinned machine: {err}"))
}

fn pinned_ticket_body() -> Result<TicketBody, String> {
    let ws_low: WorkspaceId = "01a25700-0000-7000-8000-000000000010"
        .parse()
        .map_err(|err| format!("ws low: {err}"))?;
    let ws_high: WorkspaceId = "01a25700-0000-7000-8000-000000000011"
        .parse()
        .map_err(|err| format!("ws high: {err}"))?;
    TicketBody::try_new(
        pinned_kid()?,
        pinned_ticket_id()?,
        pinned_org()?,
        pinned_person()?,
        pinned_machine()?,
        FIXED_ISSUED_AT_MS,
        FIXED_EXPIRES_AT_MS,
        7,
        3,
        vec![
            WorkspaceGrant {
                workspace_id: ws_low,
                permissions: WorkspacePermissions::Read,
                workspace_auth_epoch: 11,
                allowance_generation: 21,
            },
            WorkspaceGrant {
                workspace_id: ws_high,
                permissions: WorkspacePermissions::ReadWrite,
                workspace_auth_epoch: 12,
                allowance_generation: 22,
            },
        ],
    )
    .map_err(|err| format!("pinned body: {err}"))
}

fn pinned_key_set(state: KeyState, purpose: KeyPurpose) -> Result<ValidatedTicketKeySet, String> {
    ValidatedTicketKeySet::try_new(
        42,
        [TicketKeyEntry {
            kid: pinned_kid()?,
            algorithm: KeyAlgorithm::MlDsa65,
            purpose,
            state,
            public_key: vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW.to_vec(),
            validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
        }],
    )
    .map_err(|err| format!("pinned key set: {err}"))
}

async fn verify_counting<V: MlDsa65Verification>(
    verification: &V,
    calls: &AtomicUsize,
    token: &[u8],
    authority: &AuthorityContext<'_>,
    now_ms: u64,
) -> Result<VerifiedWorkspaceCapabilityTicket, TicketVerifyWithError<VerifyFailure>> {
    let pending = prepare_ticket_verification(token, authority, now_ms)?;
    calls.fetch_add(1, Ordering::SeqCst);
    let outcome = match verification
        .verify_ml_dsa_65(
            pending.public_key(),
            pending.signed_message(),
            pending.signature(),
        )
        .await
        .map_err(TicketVerifyWithError::Verifier)?
    {
        SignatureValidity::Valid => SignatureCheckOutcome::Valid,
        SignatureValidity::Invalid => SignatureCheckOutcome::Invalid,
    };
    pending
        .finish(outcome)
        .map_err(TicketVerifyWithError::Refused)
}

/// Signs and encodes the pinned canonical v1 ticket with the host's real
/// `MlDsa65Signing` adapter so the other host can verify it end-to-end.
pub async fn sign_pinned_ticket_token<S: MlDsa65Signing>(signing: &S) -> Result<String, String> {
    let body = pinned_ticket_body()?;
    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let key = signing
        .ml_dsa_65_signing_key_from_seed(&seed)
        .await
        .map_err(|err| format!("signing key: {err:?}"))?;
    let signature = signing
        .sign_ml_dsa_65(&key, &body.signed_message())
        .await
        .map_err(|err| format!("sign: {err:?}"))?;
    Ok(body.encode_signed_token(&signature))
}

/// Verifies a foreign host's signed v1 ticket token through the shared
/// `workspace-capability-ticket` verifier and the local host's real
/// `MlDsa65Verification` adapter on both Router and Daemon authority contexts.
pub async fn verify_foreign_ticket_token<V: MlDsa65Verification>(
    verification: &V,
    token: &str,
) -> Option<String> {
    let expected_body = match pinned_ticket_body() {
        Ok(body) => body,
        Err(err) => return Some(err),
    };
    let key_set = match pinned_key_set(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket) {
        Ok(set) => set,
        Err(err) => return Some(err),
    };
    let org = match pinned_org() {
        Ok(id) => id,
        Err(err) => return Some(err),
    };
    let person = match pinned_person() {
        Ok(id) => id,
        Err(err) => return Some(err),
    };
    let machine = match pinned_machine() {
        Ok(id) => id,
        Err(err) => return Some(err),
    };
    let mut members = BTreeSet::new();
    members.insert(person);
    let router_ctx = AuthorityContext::for_router(org, machine, &members, &key_set);
    let daemon_ctx = AuthorityContext::for_daemon(org, person, machine, &key_set);

    for (label, ctx) in [("router", router_ctx), ("daemon", daemon_ctx)] {
        let calls = AtomicUsize::new(0);
        match verify_counting(verification, &calls, token.as_bytes(), &ctx, FIXED_NOW_MS).await {
            Ok(verified) => {
                if calls.load(Ordering::SeqCst) != 1 {
                    return Some(format!("{label}: expected 1 verifier call"));
                }
                if verified.body() != &expected_body {
                    return Some(format!(
                        "{label}: verified claims differ from canonical body"
                    ));
                }
            }
            Err(err) => {
                return Some(format!(
                    "{label}: foreign ticket verification failed: {err:?}"
                ));
            }
        }
    }
    None
}

pub async fn run_ticket_v1_conformance<S, V>(
    signing: &S,
    verification: &V,
) -> Vec<CryptoCaseOutcome>
where
    S: MlDsa65Signing,
    V: MlDsa65Verification,
{
    vec![
        CryptoCaseOutcome::checked(
            ENCODER_MATCHES_FIXTURE,
            case_encoder_matches_independent_fixture().err(),
        ),
        CryptoCaseOutcome::checked(
            VERIFIES_PINNED_TOKEN,
            case_verifies_independent_pinned_token(verification)
                .await
                .err(),
        ),
        CryptoCaseOutcome::checked(
            HOST_SIGNED_TOKEN_VERIFIES,
            case_host_signed_tokens_verify(signing, verification)
                .await
                .err(),
        ),
        CryptoCaseOutcome::checked(
            SINGLE_RULE_VIOLATIONS,
            case_single_rule_decoding_violations(verification)
                .await
                .err(),
        ),
        CryptoCaseOutcome::checked(
            AUTHORITY_BINDING,
            case_authority_binding(verification).await.err(),
        ),
        CryptoCaseOutcome::checked(
            KEY_SET_AND_FENCE,
            case_key_set_and_downgrade_fence(verification).await.err(),
        ),
        CryptoCaseOutcome::checked(
            REFUSES_TAMPERED_SIGNATURE,
            case_refuses_tampered_signature(verification).await.err(),
        ),
    ]
}

fn case_encoder_matches_independent_fixture() -> Result<(), String> {
    let body = pinned_ticket_body()?;
    if body.encode_body().as_slice() != vectors::TICKET_V1_BODY {
        return Err("encoded body differs from independent Node fixture".to_owned());
    }
    if body.signed_message().as_slice() != vectors::TICKET_V1_SIGNED_MESSAGE {
        return Err("signed message differs from independent Node fixture".to_owned());
    }
    let token = body.encode_signed_token(&vectors::TICKET_V1_SIGNATURE);
    if token.as_bytes() != vectors::TICKET_V1_TOKEN_ASCII {
        return Err("encoded token differs from independent Node fixture".to_owned());
    }
    Ok(())
}

async fn case_verifies_independent_pinned_token<V: MlDsa65Verification>(
    verification: &V,
) -> Result<(), String> {
    let token = std::str::from_utf8(vectors::TICKET_V1_TOKEN_ASCII)
        .map_err(|_| "pinned token is not ASCII".to_owned())?;
    if let Some(failure) = verify_foreign_ticket_token(verification, token).await {
        return Err(failure);
    }
    Ok(())
}

async fn case_host_signed_tokens_verify<S: MlDsa65Signing, V: MlDsa65Verification>(
    signing: &S,
    verification: &V,
) -> Result<(), String> {
    let token = sign_pinned_ticket_token(signing).await?;
    if let Some(failure) = verify_foreign_ticket_token(verification, &token).await {
        return Err(failure);
    }

    // Worst-case 160-workspace ticket signed and verified through the real host adapter.
    let grants: Vec<WorkspaceGrant> = (1_u16..=160)
        .map(|i| {
            let [hi, lo] = (0x1000_u16 + i).to_be_bytes();
            let id = WorkspaceId::from_bytes([
                0x01, 0xa2, 0x57, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
                hi, lo,
            ])
            .map_err(|err| format!("grant id {i}: {err}"))?;
            Ok(WorkspaceGrant {
                workspace_id: id,
                permissions: WorkspacePermissions::ReadWrite,
                workspace_auth_epoch: u64::from(i),
                allowance_generation: u64::from(i) + 50,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let max_body = TicketBody::try_new(
        pinned_kid()?,
        pinned_ticket_id()?,
        pinned_org()?,
        pinned_person()?,
        pinned_machine()?,
        FIXED_ISSUED_AT_MS,
        FIXED_EXPIRES_AT_MS,
        7,
        3,
        grants,
    )
    .map_err(|err| format!("160-workspace body: {err}"))?;
    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let key = signing
        .ml_dsa_65_signing_key_from_seed(&seed)
        .await
        .map_err(|err| format!("signing key: {err:?}"))?;
    let sig = signing
        .sign_ml_dsa_65(&key, &max_body.signed_message())
        .await
        .map_err(|err| format!("sign 160-workspace: {err:?}"))?;
    let max_token = max_body.encode_signed_token(&sig);
    if max_token.len() != 11_610 || max_token.len() > MAX_SWITCHBOARD_TICKET_BYTES {
        return Err(format!(
            "unexpected 160-workspace token len {}",
            max_token.len()
        ));
    }
    let key_set = pinned_key_set(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket)?;
    let ctx =
        AuthorityContext::for_daemon(pinned_org()?, pinned_person()?, pinned_machine()?, &key_set);
    let calls = AtomicUsize::new(0);
    let verified = verify_counting(
        verification,
        &calls,
        max_token.as_bytes(),
        &ctx,
        FIXED_NOW_MS,
    )
    .await
    .map_err(|err| format!("verify 160-workspace: {err:?}"))?;
    if calls.load(Ordering::SeqCst) != 1 || verified.grants().len() != 160 {
        return Err("160-workspace ticket verification count or grant length mismatch".to_owned());
    }
    Ok(())
}

async fn assert_zero_call_refusal<V: MlDsa65Verification>(
    verification: &V,
    label: &str,
    token: &[u8],
    ctx: &AuthorityContext<'_>,
    now_ms: u64,
    expected: TicketVerificationError,
) -> Result<(), String> {
    let calls = AtomicUsize::new(0);
    let observed = verify_counting(verification, &calls, token, ctx, now_ms).await;
    if observed != Err(TicketVerifyWithError::Refused(expected)) {
        return Err(format!(
            "{label}: expected {expected:?}, observed {observed:?}"
        ));
    }
    if calls.load(Ordering::SeqCst) != 0 {
        return Err(format!(
            "{label}: verifier was called {} times (must be 0)",
            calls.load(Ordering::SeqCst)
        ));
    }
    Ok(())
}

async fn case_single_rule_decoding_violations<V: MlDsa65Verification>(
    verification: &V,
) -> Result<(), String> {
    let key_set = pinned_key_set(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket)?;
    let ctx =
        AuthorityContext::for_daemon(pinned_org()?, pinned_person()?, pinned_machine()?, &key_set);
    let mut base_wire =
        Vec::with_capacity(vectors::TICKET_V1_BODY.len() + vectors::TICKET_V1_SIGNATURE.len());
    base_wire.extend_from_slice(vectors::TICKET_V1_BODY);
    base_wire.extend_from_slice(&vectors::TICKET_V1_SIGNATURE);
    let b64 = |wire: &[u8]| URL_SAFE_NO_PAD.encode(wire).into_bytes();

    // Step 1: over cap (16,385 B).
    let over_cap = vec![b'A'; MAX_SWITCHBOARD_TICKET_BYTES + 1];
    assert_zero_call_refusal(
        verification,
        "over-cap",
        &over_cap,
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::TokenTooLarge,
    )
    .await?;

    // Step 2: padding, wrong alphabet, non-canonical tail bits (mod 4 == 2).
    let mut padded = vectors::TICKET_V1_TOKEN_ASCII.to_vec();
    padded.push(b'=');
    assert_zero_call_refusal(
        verification,
        "b64-padded",
        &padded,
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut non_canonical_tail = vectors::TICKET_V1_TOKEN_ASCII.to_vec();
    // Pinned 2-grant wire is 184 + 3309 = 3493 bytes; 3493 % 3 == 1 => b64 len % 4 == 2.
    if let Some(last) = non_canonical_tail.last_mut()
        && let Some(pos) = alphabet.iter().position(|&c| c == *last)
        && let Some(&flipped) = alphabet.get(pos ^ 0x01)
    {
        *last = flipped;
    }
    assert_zero_call_refusal(
        verification,
        "b64-non-canonical-tail",
        &non_canonical_tail,
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    // Step 3: count & length rules.
    let mut count_zero = base_wire.clone();
    if let Some(slot) = count_zero.get_mut(114..116) {
        slot.copy_from_slice(&0_u16.to_be_bytes());
    }
    assert_zero_call_refusal(
        verification,
        "workspace-count-0",
        &b64(&count_zero),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    let mut extra_byte = base_wire.clone();
    extra_byte.push(0x00);
    assert_zero_call_refusal(
        verification,
        "exact-length-plus-1",
        &b64(&extra_byte),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    // Step 4: version & alg.
    let mut bad_version = base_wire.clone();
    if let Some(b) = bad_version.get_mut(0) {
        *b = 0x02;
    }
    assert_zero_call_refusal(
        verification,
        "bad-version",
        &b64(&bad_version),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    let mut bad_alg = base_wire.clone();
    if let Some(b) = bad_alg.get_mut(1) {
        *b = 0x02;
    }
    assert_zero_call_refusal(
        verification,
        "bad-alg",
        &b64(&bad_alg),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    // Step 5: UUIDv7 version & variant on header and grant ids.
    for (name, offset) in [("kid", 2_usize), ("grant0", 116_usize)] {
        let mut bad_v4 = base_wire.clone();
        if let Some(b) = bad_v4.get_mut(offset + 6) {
            *b = (*b & 0x0F) | 0x40;
        }
        assert_zero_call_refusal(
            verification,
            &format!("uuid-v4-{name}"),
            &b64(&bad_v4),
            &ctx,
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        )
        .await?;

        let mut bad_variant = base_wire.clone();
        if let Some(b) = bad_variant.get_mut(offset + 8) {
            *b &= 0x3F;
        }
        assert_zero_call_refusal(
            verification,
            &format!("uuid-variant-{name}"),
            &b64(&bad_variant),
            &ctx,
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        )
        .await?;
    }

    // Step 6: unsorted grants, bad permissions, non-zero session_grant_count.
    let mut unsorted = base_wire.clone();
    let g0 = unsorted.get(116..132).map(<[u8]>::to_vec);
    let g1 = unsorted.get(149..165).map(<[u8]>::to_vec);
    if let (Some(g0), Some(g1)) = (g0, g1) {
        if let Some(s) = unsorted.get_mut(116..132) {
            s.copy_from_slice(&g1);
        }
        if let Some(s) = unsorted.get_mut(149..165) {
            s.copy_from_slice(&g0);
        }
    }
    assert_zero_call_refusal(
        verification,
        "unsorted-grants",
        &b64(&unsorted),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    let mut bad_perm = base_wire.clone();
    if let Some(b) = bad_perm.get_mut(116 + 16) {
        *b = 0x04;
    }
    assert_zero_call_refusal(
        verification,
        "bad-permissions",
        &b64(&bad_perm),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    let mut bad_sessions = base_wire.clone();
    if let Some(s) = bad_sessions.get_mut(182..184) {
        s.copy_from_slice(&1_u16.to_be_bytes());
    }
    assert_zero_call_refusal(
        verification,
        "nonzero-session-grants",
        &b64(&bad_sessions),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    )
    .await?;

    // Step 7: time boundaries on the pinned signed token (and overflow / TTL > 300s).
    // Positive controls at exact skew equality boundaries on the REAL pinned signed token:
    for (label, now) in [
        (
            "boundary-issued-eq-now-plus-skew",
            FIXED_ISSUED_AT_MS - CLOCK_SKEW_MS,
        ),
        (
            "boundary-now-1ms-before-expires-plus-skew",
            FIXED_EXPIRES_AT_MS + CLOCK_SKEW_MS - 1,
        ),
    ] {
        let calls = AtomicUsize::new(0);
        verify_counting(
            verification,
            &calls,
            vectors::TICKET_V1_TOKEN_ASCII,
            &ctx,
            now,
        )
        .await
        .map_err(|err| format!("{label}: {err:?}"))?;
        if calls.load(Ordering::SeqCst) != 1 {
            return Err(format!("{label}: expected 1 verifier call"));
        }
    }

    assert_zero_call_refusal(
        verification,
        "issued-too-far-ahead",
        vectors::TICKET_V1_TOKEN_ASCII,
        &ctx,
        FIXED_ISSUED_AT_MS - CLOCK_SKEW_MS - 1,
        TicketVerificationError::InvalidTimeWindow,
    )
    .await?;
    assert_zero_call_refusal(
        verification,
        "expired-at-exact-skew-boundary",
        vectors::TICKET_V1_TOKEN_ASCII,
        &ctx,
        FIXED_EXPIRES_AT_MS + CLOCK_SKEW_MS,
        TicketVerificationError::InvalidTimeWindow,
    )
    .await?;
    assert_zero_call_refusal(
        verification,
        "now-overflow",
        vectors::TICKET_V1_TOKEN_ASCII,
        &ctx,
        u64::MAX,
        TicketVerificationError::InvalidTimeWindow,
    )
    .await?;

    let mut ttl_over = base_wire.clone();
    if let Some(s) = ttl_over.get_mut(90..98) {
        s.copy_from_slice(&(FIXED_ISSUED_AT_MS + MAX_TICKET_TTL_MS + 1).to_be_bytes());
    }
    assert_zero_call_refusal(
        verification,
        "ttl-over-300s",
        &b64(&ttl_over),
        &ctx,
        FIXED_NOW_MS,
        TicketVerificationError::InvalidTimeWindow,
    )
    .await?;

    Ok(())
}

async fn case_authority_binding<V: MlDsa65Verification>(verification: &V) -> Result<(), String> {
    let key_set = pinned_key_set(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket)?;
    let org = pinned_org()?;
    let other_org: OrganizationId = "01a25700-0000-7000-8000-0000000000f3"
        .parse()
        .map_err(|err| format!("other org: {err}"))?;
    let person_a = pinned_person()?;
    let person_b = other_person()?;
    let machine = pinned_machine()?;
    let other_machine: MachineId = "01a25700-0000-7000-8000-0000000000f5"
        .parse()
        .map_err(|err| format!("other machine: {err}"))?;

    let mut floors_with_a = BTreeMap::new();
    floors_with_a.insert(person_a, 3_i64);
    let mut floors_with_b_only = BTreeMap::new();
    floors_with_b_only.insert(person_b, 3_i64);

    // Matched positive controls first.
    for (label, ctx) in [
        (
            "router-positive",
            AuthorityContext::for_router(org, machine, &floors_with_a, &key_set),
        ),
        (
            "daemon-positive",
            AuthorityContext::for_daemon(org, person_a, machine, &key_set),
        ),
    ] {
        let calls = AtomicUsize::new(0);
        verify_counting(
            verification,
            &calls,
            vectors::TICKET_V1_TOKEN_ASCII,
            &ctx,
            FIXED_NOW_MS,
        )
        .await
        .map_err(|err| format!("{label}: {err:?}"))?;
        if calls.load(Ordering::SeqCst) != 1 {
            return Err(format!("{label}: expected 1 verifier call"));
        }
    }

    // Keep the signed ticket fixed; vary org, person, machine independently on both feeds.
    let mismatches = [
        (
            "router-wrong-org",
            AuthorityContext::for_router(other_org, machine, &floors_with_a, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "router-wrong-machine",
            AuthorityContext::for_router(org, other_machine, &floors_with_a, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "router-unknown-person",
            AuthorityContext::for_router(org, machine, &floors_with_b_only, &key_set),
            TicketVerificationError::UnknownPerson,
        ),
        (
            "daemon-wrong-org",
            AuthorityContext::for_daemon(other_org, person_a, machine, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "daemon-wrong-machine",
            AuthorityContext::for_daemon(org, person_a, other_machine, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "daemon-person-a-ticket-on-person-b-feed",
            AuthorityContext::for_daemon(org, person_b, machine, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
    ];
    for (label, ctx, expected) in mismatches {
        assert_zero_call_refusal(
            verification,
            label,
            vectors::TICKET_V1_TOKEN_ASCII,
            &ctx,
            FIXED_NOW_MS,
            expected,
        )
        .await?;
    }
    Ok(())
}

async fn case_key_set_and_downgrade_fence<V: MlDsa65Verification>(
    verification: &V,
) -> Result<(), String> {
    let kid = pinned_kid()?;
    let other_kid: TicketKeyId = "01a25700-0000-7000-8000-0000000000f1"
        .parse()
        .map_err(|err| format!("other kid: {err}"))?;
    let valid_entry = |id: TicketKeyId| TicketKeyEntry {
        kid: id,
        algorithm: KeyAlgorithm::MlDsa65,
        purpose: KeyPurpose::WorkspaceCapabilityTicket,
        state: KeyState::Active,
        public_key: vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW.to_vec(),
        validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
    };

    // Atomic rejection checks.
    if ValidatedTicketKeySet::try_new(1, [valid_entry(kid), valid_entry(kid)])
        != Err(TicketKeySetError::DuplicateKeyId { kid })
    {
        return Err("duplicate kid must reject the whole key set".to_owned());
    }
    let mut bad_alg = valid_entry(other_kid);
    bad_alg.algorithm = KeyAlgorithm::Unsupported(0x02);
    if ValidatedTicketKeySet::try_new(1, [valid_entry(kid), bad_alg])
        != Err(TicketKeySetError::UnsupportedAlgorithm { kid: other_kid })
    {
        return Err("non-ML-DSA-65 entry must reject the whole key set".to_owned());
    }
    let mut unvalidated = valid_entry(other_kid);
    unvalidated.validation = KeyValidationStatus::Unvalidated;
    if ValidatedTicketKeySet::try_new(1, [valid_entry(kid), unvalidated])
        != Err(TicketKeySetError::UnvalidatedKey { kid: other_kid })
    {
        return Err("unvalidated key must reject the whole key set".to_owned());
    }
    let mut bad_len = valid_entry(other_kid);
    bad_len.public_key = vec![0_u8; ML_DSA_65_PUBLIC_KEY_BYTES - 1];
    if ValidatedTicketKeySet::try_new(1, [valid_entry(kid), bad_len])
        != Err(TicketKeySetError::InvalidPublicKeyLength {
            kid: other_kid,
            actual: ML_DSA_65_PUBLIC_KEY_BYTES - 1,
        })
    {
        return Err("wrong public-key length must reject the whole key set".to_owned());
    }

    // Unknown kid -> typed UnknownKeyId with 0 calls.
    let empty = ValidatedTicketKeySet::try_new(5, []).map_err(|err| format!("empty set: {err}"))?;
    let empty_ctx =
        AuthorityContext::for_daemon(pinned_org()?, pinned_person()?, pinned_machine()?, &empty);
    assert_zero_call_refusal(
        verification,
        "unknown-kid",
        vectors::TICKET_V1_TOKEN_ASCII,
        &empty_ctx,
        FIXED_NOW_MS,
        TicketVerificationError::UnknownKeyId,
    )
    .await?;

    // Downgrade fence across states and purpose.
    for (state, purpose, allowed) in [
        (
            KeyState::Staged,
            KeyPurpose::WorkspaceCapabilityTicket,
            true,
        ),
        (
            KeyState::Active,
            KeyPurpose::WorkspaceCapabilityTicket,
            true,
        ),
        (KeyState::Grace, KeyPurpose::WorkspaceCapabilityTicket, true),
        (
            KeyState::Retired,
            KeyPurpose::WorkspaceCapabilityTicket,
            false,
        ),
        (
            KeyState::Revoked,
            KeyPurpose::WorkspaceCapabilityTicket,
            false,
        ),
        (KeyState::Active, KeyPurpose::Other, false),
    ] {
        let set = pinned_key_set(state, purpose)?;
        let ctx =
            AuthorityContext::for_daemon(pinned_org()?, pinned_person()?, pinned_machine()?, &set);
        if allowed {
            let calls = AtomicUsize::new(0);
            verify_counting(
                verification,
                &calls,
                vectors::TICKET_V1_TOKEN_ASCII,
                &ctx,
                FIXED_NOW_MS,
            )
            .await
            .map_err(|err| format!("state {state:?} should pass: {err:?}"))?;
            if calls.load(Ordering::SeqCst) != 1 {
                return Err(format!("state {state:?} expected 1 call"));
            }
        } else {
            assert_zero_call_refusal(
                verification,
                &format!("unusable-{state:?}-{purpose:?}"),
                vectors::TICKET_V1_TOKEN_ASCII,
                &ctx,
                FIXED_NOW_MS,
                TicketVerificationError::KeyNotUsable,
            )
            .await?;
        }
    }
    Ok(())
}

async fn case_refuses_tampered_signature<V: MlDsa65Verification>(
    verification: &V,
) -> Result<(), String> {
    let key_set = pinned_key_set(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket)?;
    let ctx =
        AuthorityContext::for_daemon(pinned_org()?, pinned_person()?, pinned_machine()?, &key_set);

    let mut tampered =
        Vec::with_capacity(vectors::TICKET_V1_BODY.len() + vectors::TICKET_V1_SIGNATURE.len());
    tampered.extend_from_slice(vectors::TICKET_V1_BODY);
    tampered.extend_from_slice(&vectors::TICKET_V1_SIGNATURE);
    if let Some(byte) = tampered.last_mut() {
        *byte ^= 0x01;
    }
    let tampered_token = URL_SAFE_NO_PAD.encode(&tampered);
    let calls = AtomicUsize::new(0);
    let observed = verify_counting(
        verification,
        &calls,
        tampered_token.as_bytes(),
        &ctx,
        FIXED_NOW_MS,
    )
    .await;
    if observed
        != Err(TicketVerifyWithError::Refused(
            TicketVerificationError::InvalidSignature,
        ))
    {
        return Err(format!(
            "tampered signature expected InvalidSignature, got {observed:?}"
        ));
    }
    if calls.load(Ordering::SeqCst) != 1 {
        return Err(format!(
            "tampered signature expected 1 verifier call, got {}",
            calls.load(Ordering::SeqCst)
        ));
    }
    Ok(())
}
