use super::{
    AuthorityContext, PendingTicketVerification, SignatureCheckOutcome, TicketVerificationError,
    TicketVerifyWithError, prepare_ticket_verification, verify_ticket_with,
};
use crate::identifiers::{
    MachineId, OrganizationId, PersonId, TicketId, TicketKeyId, WorkspaceId, WorkspacePermissions,
};
use crate::key_set::{
    KeyAlgorithm, KeyPurpose, KeyState, KeyValidationStatus, TicketKeyEntry, ValidatedTicketKeySet,
};
use crate::ticket::{
    CLOCK_SKEW_MS, MAX_SWITCHBOARD_TICKET_BYTES, MAX_TICKET_TTL_MS, ML_DSA_65_PUBLIC_KEY_BYTES,
    ML_DSA_65_SIGNATURE_BYTES, TICKET_V1_SIGNED_PREFIX, TicketBody, WorkspaceGrant,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

const FIXED_ISSUED_AT_MS: u64 = 1_800_000_000_000;
const FIXED_EXPIRES_AT_MS: u64 = FIXED_ISSUED_AT_MS + 300_000;
const FIXED_NOW_MS: u64 = FIXED_ISSUED_AT_MS + 10_000;

fn v7_bytes(tail: u16) -> [u8; 16] {
    let [hi, lo] = tail.to_be_bytes();
    [
        0x01, 0xa2, 0x57, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, hi, lo,
    ]
}

fn kid() -> TicketKeyId {
    TicketKeyId::from_bytes(v7_bytes(0x0001)).unwrap()
}

fn org() -> OrganizationId {
    OrganizationId::from_bytes(v7_bytes(0x0003)).unwrap()
}

fn person_a() -> PersonId {
    PersonId::from_bytes(v7_bytes(0x0004)).unwrap()
}

fn person_b() -> PersonId {
    PersonId::from_bytes(v7_bytes(0x00f4)).unwrap()
}

fn machine() -> MachineId {
    MachineId::from_bytes(v7_bytes(0x0005)).unwrap()
}

fn fixed_public_key() -> Vec<u8> {
    (0..ML_DSA_65_PUBLIC_KEY_BYTES)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect()
}

fn fixed_signature() -> Box<[u8; ML_DSA_65_SIGNATURE_BYTES]> {
    let mut sig = vec![0_u8; ML_DSA_65_SIGNATURE_BYTES];
    for (i, byte) in sig.iter_mut().enumerate() {
        *byte = u8::try_from((i * 7 + 3) % 251).unwrap();
    }
    sig.into_boxed_slice().try_into().unwrap()
}

/// Independently assembled canonical Track 1 §1.1 raw ticket bytes (body ‖ signature),
/// built without calling `TicketBody::encode_body`.
fn independent_canonical_wire() -> Vec<u8> {
    let mut wire = Vec::new();
    wire.extend_from_slice(&[0x01, 0x01]);
    wire.extend_from_slice(&v7_bytes(0x0001)); // kid
    wire.extend_from_slice(&v7_bytes(0x0002)); // ticket_id
    wire.extend_from_slice(&v7_bytes(0x0003)); // organization_id
    wire.extend_from_slice(&v7_bytes(0x0004)); // person_id
    wire.extend_from_slice(&v7_bytes(0x0005)); // machine_id
    wire.extend_from_slice(&FIXED_ISSUED_AT_MS.to_be_bytes());
    wire.extend_from_slice(&FIXED_EXPIRES_AT_MS.to_be_bytes());
    wire.extend_from_slice(&7_i64.to_be_bytes());
    wire.extend_from_slice(&3_i64.to_be_bytes());
    wire.extend_from_slice(&2_u16.to_be_bytes());
    // Grant 0
    wire.extend_from_slice(&v7_bytes(0x0010));
    wire.push(0x01);
    wire.extend_from_slice(&11_u64.to_be_bytes());
    wire.extend_from_slice(&21_u64.to_be_bytes());
    // Grant 1
    wire.extend_from_slice(&v7_bytes(0x0011));
    wire.push(0x03);
    wire.extend_from_slice(&12_u64.to_be_bytes());
    wire.extend_from_slice(&22_u64.to_be_bytes());
    // session_grant_count = 0
    wire.extend_from_slice(&0_u16.to_be_bytes());
    wire.extend_from_slice(fixed_signature().as_slice());
    wire
}

fn encode_wire(wire: &[u8]) -> Vec<u8> {
    URL_SAFE_NO_PAD.encode(wire).into_bytes()
}

fn key_set_with_state(state: KeyState, purpose: KeyPurpose) -> ValidatedTicketKeySet {
    ValidatedTicketKeySet::try_new(
        42,
        [TicketKeyEntry {
            kid: kid(),
            algorithm: KeyAlgorithm::MlDsa65,
            purpose,
            state,
            public_key: fixed_public_key(),
            validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
        }],
    )
    .unwrap()
}

/// Counting verification seam proving zero calls happen whenever decoding,
/// time, authority, or key-set validation refuses a ticket (F4).
struct CountingVerifier {
    calls: AtomicUsize,
    outcome: SignatureCheckOutcome,
}

impl CountingVerifier {
    fn accepting() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: SignatureCheckOutcome::Valid,
        }
    }

    fn rejecting() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: SignatureCheckOutcome::Invalid,
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn verify(
        &self,
        token: &[u8],
        authority: &AuthorityContext<'_>,
        now_ms: u64,
    ) -> Result<super::VerifiedWorkspaceCapabilityTicket, TicketVerifyWithError<&'static str>> {
        block_on_ready(verify_ticket_with(token, authority, now_ms, |_, _, _| {
            self.calls.fetch_add(1, Ordering::SeqCst);
            ready(Ok(self.outcome))
        }))
    }
}

fn block_on_ready<F: Future>(future: F) -> F::Output {
    let mut pinned = std::pin::pin!(future);
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    match Pin::as_mut(&mut pinned).poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("ready future unexpectedly returned Pending"),
    }
}

#[test]
fn positive_controls_succeed_on_router_and_daemon_contexts() {
    let wire = independent_canonical_wire();
    let token = encode_wire(&wire);
    let key_set = key_set_with_state(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket);

    let mut members_set = BTreeSet::new();
    members_set.insert(person_a());
    let router_ctx = AuthorityContext::for_router(org(), machine(), &members_set, &key_set);

    let verifier = CountingVerifier::accepting();
    let verified = verifier.verify(&token, &router_ctx, FIXED_NOW_MS).unwrap();
    assert_eq!(verifier.calls(), 1);
    assert_eq!(verified.kid(), kid());
    assert_eq!(verified.organization_id(), org());
    assert_eq!(verified.person_id(), person_a());
    assert_eq!(verified.machine_id(), machine());
    assert_eq!(verified.key_set_generation(), 42);
    assert_eq!(verified.grants().len(), 2);

    // Also prove BTreeMap<PersonId, V> works as a Router floor map.
    let mut member_floors = BTreeMap::new();
    member_floors.insert(person_a(), 3_i64);
    let router_map_ctx = AuthorityContext::for_router(org(), machine(), &member_floors, &key_set);
    let verifier_map = CountingVerifier::accepting();
    assert!(
        verifier_map
            .verify(&token, &router_map_ctx, FIXED_NOW_MS)
            .is_ok()
    );
    assert_eq!(verifier_map.calls(), 1);

    // Daemon exact-person positive control.
    let daemon_ctx = AuthorityContext::for_daemon(org(), person_a(), machine(), &key_set);
    let verifier_daemon = CountingVerifier::accepting();
    let pending: PendingTicketVerification =
        prepare_ticket_verification(&token, &daemon_ctx, FIXED_NOW_MS).unwrap();
    assert_eq!(
        pending.public_key().as_slice(),
        fixed_public_key().as_slice()
    );
    assert!(
        pending
            .signed_message()
            .starts_with(TICKET_V1_SIGNED_PREFIX)
    );
    assert_eq!(pending.signature(), fixed_signature().as_ref());
    assert!(
        verifier_daemon
            .verify(&token, &daemon_ctx, FIXED_NOW_MS)
            .is_ok()
    );
    assert_eq!(verifier_daemon.calls(), 1);
}

#[test]
fn single_rule_decoding_violations_refuse_with_zero_verifier_calls() {
    let canonical_wire = independent_canonical_wire();
    let canonical_token = encode_wire(&canonical_wire);
    let key_set = key_set_with_state(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket);
    let daemon_ctx = AuthorityContext::for_daemon(org(), person_a(), machine(), &key_set);

    // Positive baseline before single-rule mutations.
    let baseline = CountingVerifier::accepting();
    assert!(
        baseline
            .verify(&canonical_token, &daemon_ctx, FIXED_NOW_MS)
            .is_ok()
    );
    assert_eq!(baseline.calls(), 1);

    let assert_refused_zero_calls =
        |label: &str, token: &[u8], now_ms: u64, expected: TicketVerificationError| {
            let verifier = CountingVerifier::accepting();
            let observed = verifier.verify(token, &daemon_ctx, now_ms);
            assert_eq!(
                observed,
                Err(TicketVerifyWithError::Refused(expected)),
                "case {label}"
            );
            assert_eq!(
                verifier.calls(),
                0,
                "case {label} must refuse before signature verification"
            );
        };

    // Step 1: over-cap token (16,385 bytes).
    let over_cap = vec![b'A'; MAX_SWITCHBOARD_TICKET_BYTES + 1];
    assert_refused_zero_calls(
        "step1.over-cap-16385",
        &over_cap,
        FIXED_NOW_MS,
        TicketVerificationError::TokenTooLarge,
    );

    // Step 2: non-canonical base64url (empty, mod 4 == 1, padding, +, /, whitespace, non-ASCII, non-zero tail bits).
    assert_refused_zero_calls(
        "step2.empty",
        b"",
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    assert_refused_zero_calls(
        "step2.len-mod-4-eq-1",
        b"AAAAA",
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    let mut with_padding = canonical_token.clone();
    with_padding.push(b'=');
    assert_refused_zero_calls(
        "step2.padding",
        &with_padding,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    for (name, bad_byte) in [
        ("plus", b'+'),
        ("slash", b'/'),
        ("space", b' '),
        ("newline", b'\n'),
        ("non-ascii", 0x80),
    ] {
        let mut mutated = canonical_token.clone();
        mutated[0] = bad_byte;
        assert_refused_zero_calls(
            &format!("step2.bad-char-{name}"),
            &mutated,
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );
    }

    // Non-canonical tail bits when len % 4 == 2 (decoded len % 3 == 1: 1 grant -> 3,460 bytes -> 3460 % 3 == 1 -> b64 len % 4 == 2).
    let wire_1_grant = {
        let grants = vec![WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(v7_bytes(0x0010)).unwrap(),
            permissions: WorkspacePermissions::Read,
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }];
        let body = TicketBody::try_new(
            kid(),
            TicketId::from_bytes(v7_bytes(0x0002)).unwrap(),
            org(),
            person_a(),
            machine(),
            FIXED_ISSUED_AT_MS,
            FIXED_EXPIRES_AT_MS,
            7,
            3,
            grants,
        )
        .unwrap();
        let mut w = body.encode_body();
        w.extend_from_slice(fixed_signature().as_slice());
        w
    };
    assert_eq!(wire_1_grant.len() % 3, 1);
    let mut b64_mod2 = encode_wire(&wire_1_grant);
    assert_eq!(b64_mod2.len() % 4, 2);
    // Flip a low unused bit of the last base64url symbol (index 0..4 low bits).
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let last_idx = alphabet
        .iter()
        .position(|&c| c == *b64_mod2.last().unwrap())
        .unwrap();
    *b64_mod2.last_mut().unwrap() = alphabet[last_idx ^ 0x01];
    assert_refused_zero_calls(
        "step2.non-canonical-tail-bits-mod2",
        &b64_mod2,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );

    // Non-canonical tail bits when len % 4 == 3 (decoded len % 3 == 2: 2 grants -> 3,493 bytes -> 3493 % 3 == 1; 3 grants -> 3,526 % 3 == 1; wait 33 % 3 == 0! Let's check exact byte length % 3 == 2 with a 1-byte-longer wire or raw 2-byte-mod-3 base64url).
    let mut raw_mod2 = canonical_wire.clone();
    raw_mod2.push(0x00);
    assert_eq!(raw_mod2.len() % 3, 2);
    let mut b64_mod3 = encode_wire(&raw_mod2);
    assert_eq!(b64_mod3.len() % 4, 3);
    let last_idx_3 = alphabet
        .iter()
        .position(|&c| c == *b64_mod3.last().unwrap())
        .unwrap();
    *b64_mod3.last_mut().unwrap() = alphabet[last_idx_3 ^ 0x01];
    assert_refused_zero_calls(
        "step2.non-canonical-tail-bits-mod3",
        &b64_mod3,
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );

    // Step 3: decoded < 120, workspace_count == 0, workspace_count == 161, total length off by -1 / +1.
    assert_refused_zero_calls(
        "step3.decoded-under-120",
        &encode_wire(&canonical_wire[..119]),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    let mut zero_grants = canonical_wire.clone();
    zero_grants[114..116].copy_from_slice(&0_u16.to_be_bytes());
    assert_refused_zero_calls(
        "step3.workspace-count-0",
        &encode_wire(&zero_grants),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    let mut too_many_grants = canonical_wire.clone();
    too_many_grants[114..116].copy_from_slice(&161_u16.to_be_bytes());
    assert_refused_zero_calls(
        "step3.workspace-count-161",
        &encode_wire(&too_many_grants),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    assert_refused_zero_calls(
        "step3.decoded-len-short-1",
        &encode_wire(&canonical_wire[..canonical_wire.len() - 1]),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    let mut long_wire = canonical_wire.clone();
    long_wire.push(0x00);
    assert_refused_zero_calls(
        "step3.decoded-len-long-1",
        &encode_wire(&long_wire),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );

    // Step 4: bad format_version and bad alg.
    for bad_version in [0x00, 0x02] {
        let mut mutated = canonical_wire.clone();
        mutated[0] = bad_version;
        assert_refused_zero_calls(
            &format!("step4.bad-version-{bad_version}"),
            &encode_wire(&mutated),
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );
    }
    for bad_alg in [0x00, 0x02, 0xFF] {
        let mut mutated = canonical_wire.clone();
        mutated[1] = bad_alg;
        assert_refused_zero_calls(
            &format!("step4.bad-alg-{bad_alg}"),
            &encode_wire(&mutated),
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );
    }

    // Step 5: every UUIDv7 field mutated independently for version and variant.
    for (name, offset) in [
        ("kid", 2),
        ("ticket_id", 18),
        ("organization_id", 34),
        ("person_id", 50),
        ("machine_id", 66),
        ("grant0_workspace_id", 116),
        ("grant1_workspace_id", 116 + 33),
    ] {
        let mut bad_ver = canonical_wire.clone();
        bad_ver[offset + 6] = (bad_ver[offset + 6] & 0x0F) | 0x40;
        assert_refused_zero_calls(
            &format!("step5.wrong-version-{name}"),
            &encode_wire(&bad_ver),
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );

        let mut bad_var = canonical_wire.clone();
        bad_var[offset + 8] &= 0x3F;
        assert_refused_zero_calls(
            &format!("step5.wrong-variant-{name}"),
            &encode_wire(&bad_var),
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );
    }

    // Step 6: duplicate grant, descending grants, invalid permissions, session_grant_count != 0.
    let mut dup_grant = canonical_wire.clone();
    dup_grant[116 + 33..116 + 33 + 16].copy_from_slice(&v7_bytes(0x0010));
    assert_refused_zero_calls(
        "step6.duplicate-workspace-grant",
        &encode_wire(&dup_grant),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    let mut desc_grant = canonical_wire.clone();
    desc_grant[116..116 + 16].copy_from_slice(&v7_bytes(0x0011));
    desc_grant[116 + 33..116 + 33 + 16].copy_from_slice(&v7_bytes(0x0010));
    assert_refused_zero_calls(
        "step6.descending-workspace-grants",
        &encode_wire(&desc_grant),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );
    for bad_perm in [0x00, 0x04, 0x80, 0xFF] {
        let mut mutated = canonical_wire.clone();
        mutated[116 + 16] = bad_perm;
        assert_refused_zero_calls(
            &format!("step6.bad-permissions-0x{bad_perm:02x}"),
            &encode_wire(&mutated),
            FIXED_NOW_MS,
            TicketVerificationError::MalformedTicket,
        );
    }
    let mut nonzero_sessions = canonical_wire.clone();
    nonzero_sessions[116 + 66..118 + 66].copy_from_slice(&1_u16.to_be_bytes());
    assert_refused_zero_calls(
        "step6.nonzero-session-grant-count",
        &encode_wire(&nonzero_sessions),
        FIXED_NOW_MS,
        TicketVerificationError::MalformedTicket,
    );

    // Step 7: time boundaries at exact equality and overflow.
    let wire_with_times = |issued: u64, expires: u64| {
        let mut w = canonical_wire.clone();
        w[82..90].copy_from_slice(&issued.to_be_bytes());
        w[90..98].copy_from_slice(&expires.to_be_bytes());
        encode_wire(&w)
    };

    // Exact equality positive controls.
    for (label, issued, expires, now) in [
        (
            "step7.ttl-exact-300s",
            FIXED_ISSUED_AT_MS,
            FIXED_ISSUED_AT_MS + MAX_TICKET_TTL_MS,
            FIXED_ISSUED_AT_MS,
        ),
        (
            "step7.issued-at-exact-now-plus-skew",
            FIXED_NOW_MS + CLOCK_SKEW_MS,
            FIXED_NOW_MS + CLOCK_SKEW_MS + 60_000,
            FIXED_NOW_MS,
        ),
        (
            "step7.now-1ms-before-expires-plus-skew",
            FIXED_ISSUED_AT_MS,
            FIXED_EXPIRES_AT_MS,
            FIXED_EXPIRES_AT_MS + CLOCK_SKEW_MS - 1,
        ),
    ] {
        let verifier = CountingVerifier::accepting();
        assert!(
            verifier
                .verify(&wire_with_times(issued, expires), &daemon_ctx, now)
                .is_ok(),
            "boundary positive control {label}"
        );
        assert_eq!(verifier.calls(), 1);
    }

    // Exact boundary refusals and overflow.
    for (label, issued, expires, now) in [
        (
            "step7.issued-eq-expires",
            FIXED_ISSUED_AT_MS,
            FIXED_ISSUED_AT_MS,
            FIXED_ISSUED_AT_MS,
        ),
        (
            "step7.issued-gt-expires",
            FIXED_ISSUED_AT_MS + 1,
            FIXED_ISSUED_AT_MS,
            FIXED_ISSUED_AT_MS,
        ),
        (
            "step7.ttl-300s-plus-1ms",
            FIXED_ISSUED_AT_MS,
            FIXED_ISSUED_AT_MS + MAX_TICKET_TTL_MS + 1,
            FIXED_ISSUED_AT_MS,
        ),
        (
            "step7.issued-gt-now-plus-skew-by-1ms",
            FIXED_NOW_MS + CLOCK_SKEW_MS + 1,
            FIXED_NOW_MS + CLOCK_SKEW_MS + 60_001,
            FIXED_NOW_MS,
        ),
        (
            "step7.now-eq-expires-plus-skew",
            FIXED_ISSUED_AT_MS,
            FIXED_EXPIRES_AT_MS,
            FIXED_EXPIRES_AT_MS + CLOCK_SKEW_MS,
        ),
        (
            "step7.now-plus-skew-overflow",
            u64::MAX - 10_000,
            u64::MAX - 1,
            u64::MAX,
        ),
        (
            "step7.expires-plus-skew-overflow",
            u64::MAX - 10_000,
            u64::MAX,
            u64::MAX - 50_000,
        ),
    ] {
        assert_refused_zero_calls(
            label,
            &wire_with_times(issued, expires),
            now,
            TicketVerificationError::InvalidTimeWindow,
        );
    }
}

#[test]
fn authority_binding_varies_org_person_machine_and_key_independently() {
    let token = encode_wire(&independent_canonical_wire());
    let key_set = key_set_with_state(KeyState::Active, KeyPurpose::WorkspaceCapabilityTicket);

    let other_org = OrganizationId::from_bytes(v7_bytes(0x00f3)).unwrap();
    let other_machine = MachineId::from_bytes(v7_bytes(0x00f5)).unwrap();

    let mut member_a = BTreeSet::new();
    member_a.insert(person_a());
    let mut member_b_only = BTreeSet::new();
    member_b_only.insert(person_b());

    // Router context: vary org, machine, person independently against fixed ticket.
    for (label, ctx, expected) in [
        (
            "router.wrong-org",
            AuthorityContext::for_router(other_org, machine(), &member_a, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "router.wrong-machine",
            AuthorityContext::for_router(org(), other_machine, &member_a, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "router.unknown-person",
            AuthorityContext::for_router(org(), machine(), &member_b_only, &key_set),
            TicketVerificationError::UnknownPerson,
        ),
        (
            "daemon.wrong-org",
            AuthorityContext::for_daemon(other_org, person_a(), machine(), &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "daemon.wrong-machine",
            AuthorityContext::for_daemon(org(), person_a(), other_machine, &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
        (
            "daemon.person-a-ticket-on-person-b-feed",
            AuthorityContext::for_daemon(org(), person_b(), machine(), &key_set),
            TicketVerificationError::AuthorityMismatch,
        ),
    ] {
        let verifier = CountingVerifier::accepting();
        assert_eq!(
            verifier.verify(&token, &ctx, FIXED_NOW_MS),
            Err(TicketVerifyWithError::Refused(expected)),
            "case {label}"
        );
        assert_eq!(verifier.calls(), 0, "case {label}");
    }

    // Unknown kid -> typed UnknownKeyId with zero calls and no network fetch.
    let empty_set = ValidatedTicketKeySet::try_new(99, []).unwrap();
    let ctx_unknown_kid = AuthorityContext::for_daemon(org(), person_a(), machine(), &empty_set);
    let verifier_unknown = CountingVerifier::accepting();
    assert_eq!(
        verifier_unknown.verify(&token, &ctx_unknown_kid, FIXED_NOW_MS),
        Err(TicketVerifyWithError::Refused(
            TicketVerificationError::UnknownKeyId
        ))
    );
    assert_eq!(verifier_unknown.calls(), 0);

    // Downgrade fence states & purpose.
    for (state, purpose, expected_ok) in [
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
        let set = key_set_with_state(state, purpose);
        let ctx = AuthorityContext::for_daemon(org(), person_a(), machine(), &set);
        let verifier = CountingVerifier::accepting();
        let observed = verifier.verify(&token, &ctx, FIXED_NOW_MS);
        if expected_ok {
            assert!(observed.is_ok(), "{state:?} / {purpose:?} must be accepted");
            assert_eq!(verifier.calls(), 1);
        } else {
            assert_eq!(
                observed,
                Err(TicketVerifyWithError::Refused(
                    TicketVerificationError::KeyNotUsable
                )),
                "{state:?} / {purpose:?} must be refused"
            );
            assert_eq!(verifier.calls(), 0);
        }
    }

    // Signature invalid verdict returns InvalidSignature after exactly 1 call.
    let ctx = AuthorityContext::for_daemon(org(), person_a(), machine(), &key_set);
    let rejecting = CountingVerifier::rejecting();
    assert_eq!(
        rejecting.verify(&token, &ctx, FIXED_NOW_MS),
        Err(TicketVerifyWithError::Refused(
            TicketVerificationError::InvalidSignature
        ))
    );
    assert_eq!(rejecting.calls(), 1);
}

#[test]
fn hegel_valid_tickets_round_trip_and_single_mutations_refuse_before_verify() {
    use hegel::generators as gs;

    let mut reached = BTreeMap::from([
        ("router_valid", 0_usize),
        ("daemon_valid", 0),
        ("bad_version", 0),
        ("bad_alg", 0),
        ("bad_permissions", 0),
        ("bad_uuid_v4", 0),
        ("expired_boundary", 0),
        ("nonzero_sessions", 0),
    ]);

    hegel::Hegel::new(|tc| {
        let grant_count = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
        let mut workspace_ids = BTreeSet::new();
        while workspace_ids.len() < grant_count {
            let tail = tc.draw(gs::integers::<u16>());
            workspace_ids.insert(WorkspaceId::from_bytes(v7_bytes(tail)).unwrap());
        }
        let grants: Vec<WorkspaceGrant> = workspace_ids
            .into_iter()
            .map(|workspace_id| {
                let perm_byte = tc.draw(gs::integers::<u8>().min_value(1).max_value(3));
                WorkspaceGrant {
                    workspace_id,
                    permissions: WorkspacePermissions::from_byte(perm_byte).unwrap(),
                    workspace_auth_epoch: tc.draw(gs::integers::<u64>()),
                    allowance_generation: tc.draw(gs::integers::<u64>()),
                }
            })
            .collect();

        let issued_at_ms = tc.draw(
            gs::integers::<u64>()
                .min_value(1_000_000)
                .max_value(2_000_000_000_000),
        );
        let ttl_ms = tc.draw(
            gs::integers::<u64>()
                .min_value(1)
                .max_value(MAX_TICKET_TTL_MS),
        );
        let expires_at_ms = issued_at_ms + ttl_ms;
        let now_offset = tc.draw(
            gs::integers::<u64>()
                .min_value(0)
                .max_value(ttl_ms + CLOCK_SKEW_MS - 1),
        );
        let now_ms = issued_at_ms + now_offset;

        let ticket_kid = TicketKeyId::from_bytes(v7_bytes(tc.draw(gs::integers::<u16>()))).unwrap();
        let ticket_id = TicketId::from_bytes(v7_bytes(tc.draw(gs::integers::<u16>()))).unwrap();
        let ticket_org =
            OrganizationId::from_bytes(v7_bytes(tc.draw(gs::integers::<u16>()))).unwrap();
        let ticket_person = PersonId::from_bytes(v7_bytes(tc.draw(gs::integers::<u16>()))).unwrap();
        let ticket_machine =
            MachineId::from_bytes(v7_bytes(tc.draw(gs::integers::<u16>()))).unwrap();
        let org_rev = tc.draw(gs::integers::<i64>());
        let person_rev = tc.draw(gs::integers::<i64>());

        let body = TicketBody::try_new(
            ticket_kid,
            ticket_id,
            ticket_org,
            ticket_person,
            ticket_machine,
            issued_at_ms,
            expires_at_ms,
            org_rev,
            person_rev,
            grants,
        )
        .unwrap();
        let sig = fixed_signature();
        let token = body.encode_signed_token(&sig);
        assert!(token.len() <= MAX_SWITCHBOARD_TICKET_BYTES);

        let key_set = ValidatedTicketKeySet::try_new(
            7,
            [TicketKeyEntry {
                kid: ticket_kid,
                algorithm: KeyAlgorithm::MlDsa65,
                purpose: KeyPurpose::WorkspaceCapabilityTicket,
                state: KeyState::Active,
                public_key: fixed_public_key(),
                validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
            }],
        )
        .unwrap();

        let use_router = tc.draw(gs::booleans());
        let mut members = BTreeSet::new();
        members.insert(ticket_person);
        let ctx = if use_router {
            AuthorityContext::for_router(ticket_org, ticket_machine, &members, &key_set)
        } else {
            AuthorityContext::for_daemon(ticket_org, ticket_person, ticket_machine, &key_set)
        };

        let verifier = CountingVerifier::accepting();
        let verified = verifier.verify(token.as_bytes(), &ctx, now_ms).unwrap();
        assert_eq!(verifier.calls(), 1);
        assert_eq!(verified.body(), &body);
        if use_router {
            *reached.get_mut("router_valid").unwrap() += 1;
        } else {
            *reached.get_mut("daemon_valid").unwrap() += 1;
        }

        // Apply one drawn single-rule violation and assert refusal with 0 verifier calls.
        let mutation = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
        let mut wire = body.encode_body();
        wire.extend_from_slice(sig.as_slice());

        let (label, mutated_token, check_now, expected_err) = match mutation {
            0 => {
                wire[0] = 0x02;
                (
                    "bad_version",
                    encode_wire(&wire),
                    now_ms,
                    TicketVerificationError::MalformedTicket,
                )
            }
            1 => {
                wire[1] = 0x02;
                (
                    "bad_alg",
                    encode_wire(&wire),
                    now_ms,
                    TicketVerificationError::MalformedTicket,
                )
            }
            2 => {
                wire[116 + 16] = 0x04;
                (
                    "bad_permissions",
                    encode_wire(&wire),
                    now_ms,
                    TicketVerificationError::MalformedTicket,
                )
            }
            3 => {
                wire[18 + 6] = (wire[18 + 6] & 0x0F) | 0x40;
                (
                    "bad_uuid_v4",
                    encode_wire(&wire),
                    now_ms,
                    TicketVerificationError::MalformedTicket,
                )
            }
            4 => (
                "expired_boundary",
                token.into_bytes(),
                expires_at_ms + CLOCK_SKEW_MS,
                TicketVerificationError::InvalidTimeWindow,
            ),
            _ => {
                let offset = 116 + body.grants().len() * 33;
                wire[offset..offset + 2].copy_from_slice(&1_u16.to_be_bytes());
                (
                    "nonzero_sessions",
                    encode_wire(&wire),
                    now_ms,
                    TicketVerificationError::MalformedTicket,
                )
            }
        };
        let mutated_verifier = CountingVerifier::accepting();
        assert_eq!(
            mutated_verifier.verify(&mutated_token, &ctx, check_now),
            Err(TicketVerifyWithError::Refused(expected_err))
        );
        assert_eq!(mutated_verifier.calls(), 0);
        *reached.get_mut(label).unwrap() += 1;
    })
    .run();

    for (label, count) in reached {
        assert!(count > 0, "Hegel campaign did not reach {label}");
    }
}
