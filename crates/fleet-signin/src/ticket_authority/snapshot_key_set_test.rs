//! F1 (R3 review; PQ contract §1.3): a snapshot's published key set is applied atomically, and a
//! duplicate `kid` rejects the whole set. The receiver drops the session, a `Ready` that follows
//! cannot make it serve, and every ticket is refused until a fresh session syncs. A log delta
//! repeating a key step after the snapshot is not a duplicate: catch-up overlaps the snapshot by
//! design and stays idempotent.

use super::{ISSUED, KID, PERSON_A, admit, floors, key_pair, router, signed_ticket, sync};
use crate::ticket_authority::{
    AuthorityTableError, FeedReception, FeedResyncCause, FeedStatus, TicketAdmissionRefusal,
    TicketAuthorityFeed,
};
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationPush,
    RevocationSyncChunk, RevocationSyncReady, TicketAuthorityFeedFrame,
};

/// The public key that signs the tickets these tests present.
fn signing_key() -> String {
    URL_SAFE_NO_PAD.encode(key_pair().public_key().as_ref())
}

/// A different, valid ML-DSA-65 public key.
fn other_key() -> String {
    let other = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[9_u8; 32]).unwrap();
    URL_SAFE_NO_PAD.encode(other.public_key().as_ref())
}

fn published(lifecycle: PublishedKeyState, public_key: String) -> PublishedTicketKey {
    PublishedTicketKey {
        kid: KID.parse().unwrap(),
        lifecycle,
        public_key,
    }
}

fn chunk(
    index: u32,
    last: bool,
    ticket_keys: Vec<PublishedTicketKey>,
    floors: Vec<AuthorityFloor>,
) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
        sync_id: sync(),
        snapshot_seq: 1,
        chunk_index: index,
        is_last_chunk: last,
        ticket_keys,
        floors,
    })
}

fn ready() -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
        sync_id: sync(),
        last_stream_seq: 0,
        ready_durable_seq: 1,
    })
}

/// Opens a session, receives `chunks`, then Central's `Ready`; returns every reception.
fn sync_with(
    feed: &mut TicketAuthorityFeed,
    chunks: Vec<TicketAuthorityFeedFrame>,
) -> Vec<FeedReception> {
    feed.begin(sync());
    chunks
        .into_iter()
        .chain([ready()])
        .map(|frame| feed.receive(frame))
        .collect()
}

/// The snapshot was refused with `cause`, the following `Ready` did not make the feed serve, and
/// the ticket is refused.
fn expect_refused_snapshot(
    feed: &TicketAuthorityFeed,
    receptions: &[FeedReception],
    cause: &FeedResyncCause,
) {
    assert!(
        receptions.contains(&FeedReception::Resync(cause.clone())),
        "the snapshot was not refused with {cause:?}: {receptions:?}"
    );
    assert!(
        !receptions.iter().any(|reception| matches!(
            reception,
            FeedReception::Applied {
                became_ready: true,
                ..
            }
        )),
        "a refused snapshot became ready: {receptions:?}"
    );
    assert!(!matches!(feed.status(), FeedStatus::Ready { .. }));
    assert!(feed.ready_table().is_none());
    assert_eq!(
        admit(feed, &router(), &signed_ticket(PERSON_A, ISSUED)),
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    );
}

fn duplicate() -> FeedResyncCause {
    FeedResyncCause::Malformed(AuthorityTableError::DuplicateKey {
        kid: KID.parse().unwrap(),
    })
}

#[test]
fn a_snapshot_publishing_each_key_once_serves_and_admits() {
    let mut feed = TicketAuthorityFeed::default();
    let receptions = sync_with(
        &mut feed,
        vec![chunk(
            0,
            true,
            vec![published(PublishedKeyState::Active, signing_key())],
            floors(ISSUED, PERSON_A, true),
        )],
    );
    assert!(
        matches!(
            receptions.last(),
            Some(FeedReception::Applied {
                became_ready: true,
                ..
            })
        ),
        "{receptions:?}"
    );
    assert!(admit(&feed, &router(), &signed_ticket(PERSON_A, ISSUED)).is_ok());
}

#[test]
fn the_same_key_twice_in_one_snapshot_chunk_refuses_the_whole_set() {
    let mut feed = TicketAuthorityFeed::default();
    let receptions = sync_with(
        &mut feed,
        vec![chunk(
            0,
            true,
            vec![
                published(PublishedKeyState::Active, signing_key()),
                published(PublishedKeyState::Active, signing_key()),
            ],
            floors(ISSUED, PERSON_A, true),
        )],
    );
    expect_refused_snapshot(&feed, &receptions, &duplicate());
}

#[test]
fn a_key_conflicting_with_itself_in_one_snapshot_refuses_the_whole_set() {
    for keys in [
        // The same kid with two different public keys.
        vec![
            published(PublishedKeyState::Active, signing_key()),
            published(PublishedKeyState::Active, other_key()),
        ],
        // The same kid in two lifecycles.
        vec![
            published(PublishedKeyState::Staged, signing_key()),
            published(PublishedKeyState::Active, signing_key()),
        ],
        // The conflicting entry first: the order does not matter.
        vec![
            published(PublishedKeyState::Grace, other_key()),
            published(PublishedKeyState::Active, signing_key()),
        ],
    ] {
        let mut feed = TicketAuthorityFeed::default();
        let receptions = sync_with(
            &mut feed,
            vec![chunk(0, true, keys, floors(ISSUED, PERSON_A, true))],
        );
        expect_refused_snapshot(&feed, &receptions, &duplicate());
    }
}

/// Keys belong to the first chunk only, so the same key published again in a later chunk of the
/// session refuses the snapshot as out of order.
#[test]
fn the_same_key_in_two_chunks_of_one_snapshot_refuses_the_whole_set() {
    let mut floors = floors(ISSUED, PERSON_A, true);
    let rest = floors.split_off(2);
    let mut feed = TicketAuthorityFeed::default();
    let receptions = sync_with(
        &mut feed,
        vec![
            chunk(
                0,
                false,
                vec![published(PublishedKeyState::Active, signing_key())],
                floors,
            ),
            chunk(
                1,
                true,
                vec![published(PublishedKeyState::Active, signing_key())],
                rest,
            ),
        ],
    );
    expect_refused_snapshot(&feed, &receptions, &FeedResyncCause::OutOfOrder);
}

/// Catch-up overlaps the snapshot: a stage or lifecycle step the snapshot already holds arrives
/// again as a log delta, and the session stays ready and keeps admitting.
#[test]
fn a_key_step_replayed_after_the_snapshot_is_applied_idempotently() {
    let mut feed = TicketAuthorityFeed::default();
    sync_with(
        &mut feed,
        vec![chunk(
            0,
            true,
            vec![published(PublishedKeyState::Active, signing_key())],
            floors(ISSUED, PERSON_A, true),
        )],
    );
    for (stream_seq, delta) in [
        AuthorityDelta::TicketKeyStaged {
            kid: KID.parse().unwrap(),
            public_key: signing_key(),
        },
        AuthorityDelta::TicketKeyActivated {
            kid: KID.parse().unwrap(),
        },
        AuthorityDelta::TicketKeyStaged {
            kid: KID.parse().unwrap(),
            public_key: signing_key(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let reception = feed.receive(TicketAuthorityFeedFrame::Push(RevocationPush {
            sync_id: sync(),
            stream_seq: u64::try_from(stream_seq).unwrap() + 1,
            delta,
        }));
        assert!(
            matches!(reception, FeedReception::Applied { .. }),
            "{reception:?}"
        );
    }
    assert_eq!(
        feed.status(),
        FeedStatus::Ready {
            applied_stream_seq: 3
        }
    );
    assert!(admit(&feed, &router(), &signed_ticket(PERSON_A, ISSUED)).is_ok());
}
