use super::*;
use crate::{
    HandledMacCalls, MAX_SOCKET_MAC_CALL_ITEMS, MacCallDeliveryKey, MacCallKind, MacCapabilities,
    SocketMacCallState,
};

fn message(ordinal: usize) -> MessageId {
    format!("019f0000-0000-7000-8000-{ordinal:012x}")
        .parse()
        .unwrap()
}

#[test]
fn saturation_and_competing_claims_survive_attachment_round_trip() {
    let mut offers = SocketDirectMailOffers::default();
    let now: Timestamp = "2026-11-23T22:00:00Z".parse().unwrap();
    let cutoff: Timestamp = "2026-11-23T22:15:00Z".parse().unwrap();
    let gen1 = Some(AttachmentGeneration::INITIAL);
    for ordinal in 0..SOCKET_DIRECT_MAIL_LIMIT {
        assert_eq!(offers.claim(&message(ordinal), cutoff, gen1), Ok(()));
    }
    let waiting = message(SOCKET_DIRECT_MAIL_LIMIT);
    assert_eq!(
        offers.claim(&waiting, cutoff, gen1),
        Err(NotOffered::Deferred)
    );

    let persisted = serde_json::to_vec(&offers).unwrap();
    let mut reawakened: SocketDirectMailOffers = serde_json::from_slice(&persisted).unwrap();
    assert!(!reawakened.take_deferred());
    assert!(reawakened.is_claimed(&message(0)));
    assert!(!reawakened.is_claimed(&waiting));
    assert_eq!(
        reawakened.claim(&message(0), cutoff, gen1),
        Err(NotOffered::AlreadyOffered)
    );
    // ABA return at a higher attachment generation replaces the obsolete claim in place.
    let gen3 = Some(AttachmentGeneration::try_from(3_u64).unwrap());
    assert_eq!(reawakened.claim(&message(0), cutoff, gen3), Ok(()));
    assert_eq!(
        reawakened.claim(&message(0), cutoff, gen3),
        Err(NotOffered::AlreadyOffered)
    );
    reawakened.release(&message(0));
    assert!(reawakened.take_deferred());
    assert_eq!(reawakened.claim(&waiting, cutoff, gen1), Ok(()));

    assert_eq!(
        reawakened.retirement_candidates(cutoff, false).count(),
        SOCKET_DIRECT_MAIL_LIMIT
    );
    assert_eq!(reawakened.retirement_candidates(now, false).count(), 0);
    assert_eq!(
        reawakened.claim(&waiting, cutoff, gen1),
        Err(NotOffered::AlreadyOffered)
    );
}

#[test]
fn full_ledgers_leave_space_for_socket_authority_under_the_attachment_limit() {
    let mut mail = SocketDirectMailOffers::default();
    let cutoff: Timestamp = "2026-11-23T22:15:00Z".parse().unwrap();
    let gen1 = Some(AttachmentGeneration::INITIAL);
    for ordinal in 0..SOCKET_DIRECT_MAIL_LIMIT {
        assert_eq!(mail.claim(&message(ordinal), cutoff, gen1), Ok(()));
    }
    let mut calls = SocketMacCallState::default();
    calls
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap(),
        })
        .unwrap();
    let run = "019f0000-0000-7000-8000-ffffffffff00"
        .parse::<workspace_ids::RouterRunId>()
        .unwrap();
    for ordinal in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        calls
            .begin(MacCallDeliveryKey::Ending(
                format!("019f0000-0000-7000-8000-{ordinal:012x}")
                    .parse()
                    .unwrap(),
                run.clone(),
            ))
            .unwrap();
    }
    let serialized = serde_json::to_vec(&(mail, calls)).unwrap();
    assert!(
        serialized.len() < 15 * 1024,
        "ledger bytes: {}",
        serialized.len()
    );
}

#[test]
fn release_for_generation_keeps_newer_claim_and_handles_legacy_none() {
    let mut offers = SocketDirectMailOffers::default();
    let cutoff: Timestamp = "2026-11-23T22:15:00Z".parse().unwrap();
    let gen1 = Some(AttachmentGeneration::INITIAL);
    let gen3 = Some(AttachmentGeneration::try_from(3_u64).unwrap());
    let aba_id = message(0);
    let legacy_id = message(1);

    assert_eq!(offers.claim(&aba_id, cutoff, gen1), Ok(()));
    assert_eq!(offers.claim(&legacy_id, cutoff, None), Ok(()));
    for ordinal in 2..SOCKET_DIRECT_MAIL_LIMIT {
        assert_eq!(offers.claim(&message(ordinal), cutoff, gen1), Ok(()));
    }
    let waiting = message(SOCKET_DIRECT_MAIL_LIMIT);
    assert_eq!(
        offers.claim(&waiting, cutoff, gen1),
        Err(NotOffered::Deferred)
    );

    // Upgrade aba_id in place from g1 -> g3 while socket is full.
    assert_eq!(offers.claim(&aba_id, cutoff, gen3), Ok(()));
    // Stale g1 or None receipt MUST NOT release the g3 claim or open capacity.
    assert!(!offers.release_for_generation(&aba_id, gen1));
    assert!(!offers.release_for_generation(&aba_id, None));
    assert!(!offers.take_deferred());
    assert_eq!(
        offers.claim(&aba_id, cutoff, gen3),
        Err(NotOffered::AlreadyOffered)
    );
    assert_eq!(
        offers.claim(&aba_id, cutoff, gen1),
        Err(NotOffered::AlreadyOffered)
    );

    // Matching g3 receipt releases the slot and unlocks deferred refill once.
    assert!(offers.release_for_generation(&aba_id, gen3));
    assert!(offers.take_deferred());
    assert_eq!(offers.claim(&waiting, cutoff, gen1), Ok(()));

    // Legacy generation-less offer is NOT released by a generation-bearing receipt,
    // and IS released by a matching None receipt.
    assert!(!offers.release_for_generation(&legacy_id, gen1));
    assert!(offers.release_for_generation(&legacy_id, None));
}

#[test]
fn retirement_candidates_carry_claimed_generation_and_respect_cutoff_or_hint() {
    let mut offers = SocketDirectMailOffers::default();
    let before_cutoff: Timestamp = "2026-11-23T22:00:00Z".parse().unwrap();
    let cutoff: Timestamp = "2026-11-23T22:15:00Z".parse().unwrap();
    let gen1 = Some(AttachmentGeneration::INITIAL);
    let gen3 = Some(AttachmentGeneration::try_from(3_u64).unwrap());
    let moved_id = message(10);
    let aba_id = message(11);
    let legacy_id = message(12);

    assert_eq!(offers.claim(&moved_id, cutoff, gen1), Ok(()));
    assert_eq!(offers.claim(&aba_id, cutoff, gen1), Ok(()));
    assert_eq!(offers.claim(&aba_id, cutoff, gen3), Ok(()));
    assert_eq!(offers.claim(&legacy_id, cutoff, None), Ok(()));

    // Without a retirement hint before cutoff, no claims are inspected.
    assert_eq!(
        offers.retirement_candidates(before_cutoff, false).count(),
        0
    );
    assert!(!offers.has_deferred());

    // With a retirement hint before cutoff (even with deferred == false),
    // every claim is yielded with its exact claimed generation.
    let candidates: Vec<_> = offers
        .retirement_candidates(before_cutoff, true)
        .map(|(id, c, g)| (id.clone(), c, g))
        .collect();
    assert_eq!(
        candidates,
        vec![
            (moved_id.clone(), cutoff, gen1),
            (aba_id.clone(), cutoff, gen3),
            (legacy_id.clone(), cutoff, None),
        ]
    );

    // Releasing only the moved g1 claim keeps the upgraded g3 and legacy None claims intact,
    // and an old g1 retirement attempt cannot release the g3 claim for aba_id.
    assert!(offers.release_for_generation(&moved_id, gen1));
    assert!(!offers.release_for_generation(&aba_id, gen1));
    let remaining: Vec<_> = offers
        .retirement_candidates(before_cutoff, true)
        .map(|(id, _, g)| (id.clone(), g))
        .collect();
    assert_eq!(remaining, vec![(aba_id, gen3), (legacy_id, None)]);
}
