use super::{FeedBinding, TicketAdmissionRefusal, WorkspaceDenial, verify_ticket_signature};
use crate::ticket_authority::{TicketAuthorityFeed, ticket_id_bytes};
use aws_lc_rs::signature::{
    KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationPush,
    RevocationSyncChunk, RevocationSyncReady, TicketAuthorityFeedFrame,
};
use fleet_runtime_ports::{
    MlDsa65PublicKey, MlDsa65Signature, MlDsa65Verification, SignatureValidity, VerifyFailure,
};
use hegel::generators as gs;
use workspace_capability_ticket::{
    MachineId, OrganizationId, PersonId, TicketBody, TicketId, TicketKeyId,
    TicketVerificationError, WorkspaceGrant, WorkspaceId as TicketWorkspaceId,
    WorkspacePermissions,
};
use workspace_ids::{TicketAuthoritySyncId, WorkspaceId};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000b001";
const PERSON_A: &str = "019f0000-0000-7000-8000-00000000b002";
const PERSON_B: &str = "019f0000-0000-7000-8000-00000000b003";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000b004";
const WORKSPACE_A: &str = "019f0000-0000-7000-8000-00000000b005";
const WORKSPACE_B: &str = "019f0000-0000-7000-8000-00000000b006";
const KID: &str = "019f0000-0000-7000-8000-00000000b007";
const TICKET: &str = "019f0000-0000-7000-8000-00000000b008";
const SYNC: &str = "019f0000-0000-7000-8000-00000000b009";
const NOW_MS: u64 = 1_800_000_000_000;

#[path = "snapshot_key_set_test.rs"]
mod snapshot_key_set;

#[derive(Clone)]
struct AwsLcVerifier;

impl MlDsa65Verification for AwsLcVerifier {
    async fn verify_ml_dsa_65(
        &self,
        public_key: &MlDsa65PublicKey,
        message: &[u8],
        signature: &MlDsa65Signature,
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ML_DSA_65, public_key)
                .verify(message, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
    }
}

fn bytes(text: &str) -> [u8; 16] {
    ticket_id_bytes(text).unwrap()
}

fn key_pair() -> PqdsaKeyPair {
    PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7_u8; 32]).unwrap()
}

/// The fences a ticket and a feed hold; each field a fence a test can advance.
#[derive(Clone, Copy)]
struct Fences {
    organization: i64,
    person: i64,
    epoch_a: u64,
    generation_a: u64,
    epoch_b: u64,
    generation_b: u64,
}

const ISSUED: Fences = Fences {
    organization: 4,
    person: 9,
    epoch_a: 2,
    generation_a: 3,
    epoch_b: 5,
    generation_b: 1,
};

fn signed_ticket(person: &str, fences: Fences) -> String {
    signed_ticket_granting(person, fences, WorkspacePermissions::Read)
}

fn signed_ticket_granting(
    person: &str,
    fences: Fences,
    permissions: WorkspacePermissions,
) -> String {
    let grant = |workspace: &str, epoch, generation| WorkspaceGrant {
        workspace_id: TicketWorkspaceId::from_bytes(bytes(workspace)).unwrap(),
        permissions,
        workspace_auth_epoch: epoch,
        allowance_generation: generation,
    };
    let body = TicketBody::try_new(
        TicketKeyId::from_bytes(bytes(KID)).unwrap(),
        TicketId::from_bytes(bytes(TICKET)).unwrap(),
        OrganizationId::from_bytes(bytes(ORGANIZATION)).unwrap(),
        PersonId::from_bytes(bytes(person)).unwrap(),
        MachineId::from_bytes(bytes(MACHINE)).unwrap(),
        NOW_MS - 1_000,
        NOW_MS + 299_000,
        fences.organization,
        fences.person,
        vec![
            grant(WORKSPACE_A, fences.epoch_a, fences.generation_a),
            grant(WORKSPACE_B, fences.epoch_b, fences.generation_b),
        ],
    )
    .unwrap();
    let mut signature = [0_u8; 3_309];
    key_pair()
        .sign(&body.signed_message(), &mut signature)
        .unwrap();
    body.encode_signed_token(&signature)
}

fn floors(fences: Fences, person: &str, reads: bool) -> Vec<AuthorityFloor> {
    let member = |workspace: &str, epoch| AuthorityFloor::Membership {
        person_id: person.parse().unwrap(),
        workspace_id: workspace.parse().unwrap(),
        workspace_auth_epoch: epoch,
        reads_sessions: reads,
    };
    let allowed = |workspace: &str, generation| AuthorityFloor::Allowance {
        workspace_id: workspace.parse().unwrap(),
        allowance_generation: generation,
        active: true,
    };
    vec![
        AuthorityFloor::Organization {
            revision: fences.organization,
            admits: true,
        },
        AuthorityFloor::Person {
            person_id: person.parse().unwrap(),
            revision: fences.person,
            admits: true,
        },
        member(WORKSPACE_A, fences.epoch_a),
        member(WORKSPACE_B, fences.epoch_b),
        allowed(WORKSPACE_A, fences.generation_a),
        allowed(WORKSPACE_B, fences.generation_b),
    ]
}

fn sync() -> TicketAuthoritySyncId {
    SYNC.parse().unwrap()
}

fn ready_feed(fences: Fences) -> TicketAuthorityFeed {
    let mut feed = TicketAuthorityFeed::default();
    feed.begin(sync());
    feed.receive(TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
        sync_id: sync(),
        snapshot_seq: 1,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![PublishedTicketKey {
            kid: KID.parse().unwrap(),
            lifecycle: PublishedKeyState::Active,
            public_key: URL_SAFE_NO_PAD.encode(key_pair().public_key().as_ref()),
        }],
        floors: floors(fences, PERSON_A, true),
    }));
    feed.receive(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
        sync_id: sync(),
        last_stream_seq: 0,
        ready_durable_seq: 1,
    }));
    feed
}

fn router() -> FeedBinding {
    FeedBinding::router(ORGANIZATION, &MACHINE.parse().unwrap()).unwrap()
}

fn admit(
    feed: &TicketAuthorityFeed,
    binding: &FeedBinding,
    token: &str,
) -> Result<Vec<WorkspaceId>, TicketAdmissionRefusal> {
    let pending = feed.prepare_admission(binding, token.as_bytes(), NOW_MS)?;
    let verified =
        futures_util::FutureExt::now_or_never(verify_ticket_signature(pending, &AwsLcVerifier))
            .unwrap()?;
    let admitted = feed.complete_admission(&verified)?;
    Ok(admitted
        .principal
        .workspace_ticket()
        .unwrap()
        .grants()
        .iter()
        .map(|grant| grant.workspace_id.clone())
        .collect())
}

fn workspace(text: &str) -> WorkspaceId {
    text.parse().unwrap()
}

#[test]
fn a_ticket_matching_every_fence_reads_both_workspaces_offline() {
    let feed = ready_feed(ISSUED);
    let token = signed_ticket(PERSON_A, ISSUED);
    assert_eq!(
        admit(&feed, &router(), &token),
        Ok(vec![workspace(WORKSPACE_A), workspace(WORKSPACE_B)])
    );
}

#[path = "session_permissions_test.rs"]
mod session_permissions;

#[test]
fn a_feed_that_is_not_ready_admits_nothing() {
    let mut feed = ready_feed(ISSUED);
    feed.link_lost();
    assert_eq!(
        admit(&feed, &router(), &signed_ticket(PERSON_A, ISSUED)),
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    );
}

/// A tampered byte, an unknown person on the Router feed, another person on a daemon feed and
/// an oversized token are each refused before any fence.
#[test]
fn decoding_binding_and_signature_refusals() {
    let feed = ready_feed(ISSUED);
    let token = signed_ticket(PERSON_A, ISSUED);
    let mut tampered = token.into_bytes();
    let middle = tampered.len() / 2;
    tampered[middle] = if tampered[middle] == b'A' { b'B' } else { b'A' };
    assert_eq!(
        admit(&feed, &router(), std::str::from_utf8(&tampered).unwrap()),
        Err(TicketVerificationError::InvalidSignature.into())
    );
    assert_eq!(
        admit(&feed, &router(), &signed_ticket(PERSON_B, ISSUED)),
        Err(TicketVerificationError::UnknownPerson.into())
    );
    let daemon_a = FeedBinding::daemon(
        ORGANIZATION,
        &PERSON_A.parse().unwrap(),
        &MACHINE.parse().unwrap(),
    )
    .unwrap();
    assert_eq!(
        admit(&feed, &daemon_a, &signed_ticket(PERSON_B, ISSUED)),
        Err(TicketVerificationError::AuthorityMismatch.into())
    );
    assert_eq!(
        admit(&feed, &router(), &"A".repeat(16_385)),
        Err(TicketVerificationError::TokenTooLarge.into())
    );
}

fn advance(feed: &mut TicketAuthorityFeed, seq: u64, delta: AuthorityDelta) {
    feed.receive(TicketAuthorityFeedFrame::Push(RevocationPush {
        sync_id: sync(),
        stream_seq: seq,
        delta,
    }));
}

#[test]
fn an_emergency_key_revocation_refuses_a_cached_ticket_with_zero_fetch() {
    let mut feed = ready_feed(ISSUED);
    advance(
        &mut feed,
        1,
        AuthorityDelta::TicketKeyRevoked {
            kid: KID.parse().unwrap(),
        },
    );
    assert_eq!(
        admit(&feed, &router(), &signed_ticket(PERSON_A, ISSUED)),
        Err(TicketVerificationError::UnknownKeyId.into())
    );
}

/// One fence advance on the feed: which whole-ticket or per-workspace fence moved.
#[derive(Clone, Copy, Debug)]
enum Advance {
    Organization,
    Person,
    /// `Manager -> Operator` or removal: the epoch moves; removal also stops reading.
    EpochA {
        removed: bool,
    },
    /// Withdrawal: the generation moves and the allowance stops.
    WithdrawA,
    EpochB,
}

fn delta(advance: Advance, fences: &mut Fences) -> AuthorityDelta {
    let floor = match advance {
        Advance::Organization => {
            fences.organization += 1;
            AuthorityFloor::Organization {
                revision: fences.organization,
                admits: true,
            }
        }
        Advance::Person => {
            fences.person += 1;
            AuthorityFloor::Person {
                person_id: PERSON_A.parse().unwrap(),
                revision: fences.person,
                admits: true,
            }
        }
        Advance::EpochA { removed } => {
            fences.epoch_a += 1;
            AuthorityFloor::Membership {
                person_id: PERSON_A.parse().unwrap(),
                workspace_id: workspace(WORKSPACE_A),
                workspace_auth_epoch: fences.epoch_a,
                reads_sessions: !removed,
            }
        }
        Advance::WithdrawA => {
            fences.generation_a += 1;
            AuthorityFloor::Allowance {
                workspace_id: workspace(WORKSPACE_A),
                allowance_generation: fences.generation_a,
                active: false,
            }
        }
        Advance::EpochB => {
            fences.epoch_b += 1;
            AuthorityFloor::Membership {
                person_id: PERSON_A.parse().unwrap(),
                workspace_id: workspace(WORKSPACE_B),
                workspace_auth_epoch: fences.epoch_b,
                reads_sessions: true,
            }
        }
    };
    AuthorityDelta::Floor { floor }
}

/// Multi-fence verification (plan §1): a ticket-wide revision cuts the whole ticket; a
/// workspace's epoch or allowance cuts only that workspace; a ticket issued after the advance
/// reads again. The release check (`holds`) agrees with admission for the ticket admitted first.
///
/// Wrong-build falsifier: a verifier that checked only the first grant's fences, or treated a
/// workspace fence as ticket-wide, admits or refuses the wrong set here.
#[test]
fn hegel_each_fence_cuts_exactly_its_scope() {
    let mut reach = ReachTracker::new(&[
        "whole_ticket_cut",
        "only_a_cut",
        "only_b_cut",
        "fresh_ticket_reads",
        "release_cut",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let mut feed = ready_feed(ISSUED);
        let token = signed_ticket(PERSON_A, ISSUED);
        let first = admit(&feed, &router(), &token).unwrap();
        assert_eq!(first.len(), 2);
        let pending = feed
            .prepare_admission(&router(), token.as_bytes(), NOW_MS)
            .unwrap();
        let verified =
            futures_util::FutureExt::now_or_never(verify_ticket_signature(pending, &AwsLcVerifier))
                .unwrap()
                .unwrap();
        let fence = feed
            .complete_admission(&verified)
            .unwrap()
            .principal
            .revocation_fence();

        let mut fences = ISSUED;
        let (mut whole, mut a_cut, mut b_cut) = (false, false, false);
        // What the generated history leaves for workspace A, tracked here, never read back from
        // the feed: the last membership step decides whether the person still reads it, and a
        // withdrawal is never undone by these steps.
        let (mut a_member_reads, mut a_allowed) = (true, true);
        let steps = case.draw(gs::integers::<u64>().min_value(1).max_value(3));
        for seq in 1..=steps {
            let step = match case.draw(gs::integers::<u8>().max_value(5)) {
                0 => Advance::Organization,
                1 => Advance::Person,
                2 => Advance::EpochA { removed: false },
                3 => Advance::EpochA { removed: true },
                4 => Advance::WithdrawA,
                _ => Advance::EpochB,
            };
            match step {
                Advance::Organization | Advance::Person => whole = true,
                Advance::EpochA { removed } => {
                    a_cut = true;
                    a_member_reads = !removed;
                }
                Advance::WithdrawA => {
                    a_cut = true;
                    a_allowed = false;
                }
                Advance::EpochB => b_cut = true,
            }
            advance(&mut feed, seq, delta(step, &mut fences));
        }

        let expected = if whole {
            None
        } else {
            let mut reads = Vec::new();
            if !a_cut {
                reads.push(workspace(WORKSPACE_A));
            }
            if !b_cut {
                reads.push(workspace(WORKSPACE_B));
            }
            (!reads.is_empty()).then_some(reads)
        };
        let outcome = admit(&feed, &router(), &token);
        match expected {
            Some(reads) => assert_eq!(outcome, Ok(reads)),
            None => assert!(outcome.is_err(), "{outcome:?}"),
        }
        assert!(
            !feed.holds(&fence, NOW_MS),
            "the first read's reply must not be released"
        );
        // Credited only after the admission and release assertions above.
        if whole {
            reach.mark("whole_ticket_cut");
        } else if a_cut && !b_cut {
            reach.mark("only_a_cut");
        } else if b_cut && !a_cut {
            reach.mark("only_b_cut");
        }
        reach.mark("release_cut");

        // A ticket issued under the new fences reads whatever the history still allows.
        let fresh = admit(&feed, &router(), &signed_ticket(PERSON_A, fences));
        let expected_fresh = if a_member_reads && a_allowed {
            vec![workspace(WORKSPACE_A), workspace(WORKSPACE_B)]
        } else {
            vec![workspace(WORKSPACE_B)]
        };
        assert_eq!(fresh, Ok(expected_fresh));
        reach.mark("fresh_ticket_reads");
    })
    .settings(hegel::Settings::new().test_cases(150))
    .run();
    reach.assert_all_reached();
}

fn admitted_fence(
    feed: &TicketAuthorityFeed,
) -> switchboard_session_ports::RevocationFenceSnapshot {
    let pending = feed
        .prepare_admission(
            &router(),
            signed_ticket(PERSON_A, ISSUED).as_bytes(),
            NOW_MS,
        )
        .unwrap();
    let verified =
        futures_util::FutureExt::now_or_never(verify_ticket_signature(pending, &AwsLcVerifier))
            .unwrap()
            .unwrap();
    feed.complete_admission(&verified)
        .unwrap()
        .principal
        .revocation_fence()
}

/// The fence an admission captures names the signing key, the ticket's expiry and the feed
/// session that admitted it.
#[test]
fn admission_binds_the_key_the_expiry_and_the_feed_session() {
    let fence = admitted_fence(&ready_feed(ISSUED));
    let binding = fence.ticket.unwrap().binding;
    assert_eq!(binding.kid.as_str(), KID);
    assert_eq!(binding.expires_at_ms, NOW_MS + 299_000);
    assert_eq!(binding.feed_epoch, sync());
}

/// Release (R58, F2): with every floor unchanged, a read admitted earlier is still refused once
/// its signing key is revoked, once the injected clock reaches the ticket's expiry, or once a
/// different feed session is the ready one, even though that session carries equal floors.
///
/// Wrong-build falsifier: a `holds` that compared only the numeric floors releases all three.
#[test]
fn a_release_refuses_a_removed_key_an_expired_ticket_and_a_replaced_feed_session() {
    let feed = ready_feed(ISSUED);
    let fence = admitted_fence(&feed);
    let expiry = NOW_MS + 299_000;
    assert!(feed.holds(&fence, NOW_MS), "admitted and unchanged");
    assert!(
        feed.holds(&fence, expiry - 1),
        "one millisecond before expiry"
    );
    assert!(!feed.holds(&fence, expiry), "expired on the injected clock");

    let mut revoked = ready_feed(ISSUED);
    advance(
        &mut revoked,
        1,
        AuthorityDelta::TicketKeyRevoked {
            kid: KID.parse().unwrap(),
        },
    );
    assert!(
        !revoked.holds(&fence, NOW_MS),
        "the signing key was revoked"
    );

    let replacement: TicketAuthoritySyncId =
        "019f0000-0000-7000-8000-00000000b00a".parse().unwrap();
    let mut resynced = ready_feed(ISSUED);
    resynced.begin(replacement.clone());
    resynced.receive(TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
        sync_id: replacement.clone(),
        snapshot_seq: 1,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![PublishedTicketKey {
            kid: KID.parse().unwrap(),
            lifecycle: PublishedKeyState::Active,
            public_key: URL_SAFE_NO_PAD.encode(key_pair().public_key().as_ref()),
        }],
        floors: floors(ISSUED, PERSON_A, true),
    }));
    resynced.receive(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
        sync_id: replacement.clone(),
        last_stream_seq: 0,
        ready_durable_seq: 1,
    }));
    assert_eq!(resynced.ready_epoch(), Some(&replacement));
    assert!(
        !resynced.holds(&fence, NOW_MS),
        "admitted under the replaced session, equal floors notwithstanding"
    );
    assert!(
        resynced.holds(&admitted_fence(&resynced), NOW_MS),
        "a ticket admitted under the new session reads again"
    );
}

#[test]
fn a_ticket_newer_than_the_feed_waits_for_the_feed() {
    let feed = ready_feed(ISSUED);
    let newer = Fences {
        epoch_a: ISSUED.epoch_a + 1,
        ..ISSUED
    };
    let pending = feed
        .prepare_admission(&router(), signed_ticket(PERSON_A, newer).as_bytes(), NOW_MS)
        .unwrap();
    let verified =
        futures_util::FutureExt::now_or_never(verify_ticket_signature(pending, &AwsLcVerifier))
            .unwrap()
            .unwrap();
    let admitted = feed.complete_admission(&verified).unwrap();
    assert_eq!(
        admitted.denied,
        vec![(workspace(WORKSPACE_A), WorkspaceDenial::NotYetApplied)]
    );
}
