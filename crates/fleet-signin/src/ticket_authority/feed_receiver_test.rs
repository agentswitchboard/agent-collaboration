use super::{FeedReception, FeedResyncCause, FeedStatus, TicketAuthorityFeed};
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, RevocationPush, RevocationSyncChunk, RevocationSyncReady,
    TicketAuthorityFeedFrame, TicketAuthorityRefusal, TicketAuthorityRefused,
};
use hegel::generators as gs;
use workspace_ids::TicketAuthoritySyncId;

const SYNC: &str = "019f0000-0000-7000-8000-00000000a101";
const OTHER_SYNC: &str = "019f0000-0000-7000-8000-00000000a102";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000a103";

fn sync() -> TicketAuthoritySyncId {
    SYNC.parse().unwrap()
}

fn chunk(sync_id: TicketAuthoritySyncId, index: u32, last: bool) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
        sync_id,
        snapshot_seq: 7,
        chunk_index: index,
        is_last_chunk: last,
        ticket_keys: Vec::new(),
        floors: vec![AuthorityFloor::Organization {
            revision: 1,
            admits: true,
        }],
    })
}

fn push(sync_id: TicketAuthoritySyncId, stream_seq: u64) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Push(RevocationPush {
        sync_id,
        stream_seq,
        delta: AuthorityDelta::Floor {
            floor: AuthorityFloor::Allowance {
                workspace_id: WORKSPACE.parse().unwrap(),
                allowance_generation: stream_seq,
                active: true,
            },
        },
    })
}

fn ready(sync_id: TicketAuthoritySyncId, last_stream_seq: u64) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
        sync_id,
        last_stream_seq,
        ready_durable_seq: 40,
    })
}

#[test]
fn a_session_is_fenced_until_ready_names_exactly_the_pushes_applied() {
    let mut feed = TicketAuthorityFeed::default();
    assert_eq!(feed.status(), FeedStatus::Unavailable);
    feed.begin(sync());
    assert_eq!(feed.status(), FeedStatus::Syncing);
    for frame in [
        chunk(sync(), 0, false),
        chunk(sync(), 1, true),
        push(sync(), 1),
        push(sync(), 2),
    ] {
        assert!(matches!(feed.receive(frame), FeedReception::Applied { .. }));
        assert!(feed.ready_table().is_none(), "no admission before Ready");
    }
    assert!(matches!(
        feed.receive(ready(sync(), 2)),
        FeedReception::Applied {
            became_ready: true,
            ..
        }
    ));
    assert_eq!(
        feed.status(),
        FeedStatus::Ready {
            applied_stream_seq: 2
        }
    );
    assert!(matches!(
        feed.receive(push(sync(), 3)),
        FeedReception::Applied { .. }
    ));
    assert_eq!(
        feed.status(),
        FeedStatus::Ready {
            applied_stream_seq: 3
        }
    );
}

#[test]
fn a_gap_a_short_ready_or_an_early_push_drops_the_session() {
    for frames in [
        vec![chunk(sync(), 0, true), push(sync(), 2)],
        vec![chunk(sync(), 0, true), push(sync(), 1), ready(sync(), 2)],
        vec![chunk(sync(), 0, false), push(sync(), 1)],
        vec![chunk(sync(), 1, true)],
        vec![chunk(sync(), 0, true), ready(sync(), 0), push(sync(), 2)],
    ] {
        let mut feed = TicketAuthorityFeed::default();
        feed.begin(sync());
        let last = frames.into_iter().map(|frame| feed.receive(frame)).last();
        assert!(matches!(last, Some(FeedReception::Resync(_))), "{last:?}");
        assert_eq!(feed.status(), FeedStatus::Unavailable);
    }
}

#[test]
fn an_earlier_sessions_frame_is_ignored_and_a_refusal_or_link_loss_fences() {
    let mut feed = TicketAuthorityFeed::default();
    feed.begin(sync());
    feed.receive(chunk(sync(), 0, true));
    feed.receive(ready(sync(), 0));
    assert_eq!(
        feed.receive(push(OTHER_SYNC.parse().unwrap(), 1)),
        FeedReception::Stale
    );
    assert_eq!(
        feed.status(),
        FeedStatus::Ready {
            applied_stream_seq: 0
        }
    );
    feed.link_lost();
    assert!(feed.ready_table().is_none());
    feed.begin(sync());
    assert_eq!(
        feed.receive(TicketAuthorityFeedFrame::Refused(TicketAuthorityRefused {
            sync_id: sync(),
            reason: TicketAuthorityRefusal::NotPermitted {},
        })),
        FeedReception::Refused(TicketAuthorityRefusal::NotPermitted {})
    );
    assert_eq!(feed.status(), FeedStatus::Unavailable);
}

/// What one delivered frame does to a well-formed session.
#[derive(Clone, Copy, Debug)]
enum Fault {
    None,
    DropPush,
    DuplicatePush,
    ShortReady,
}

/// Stream integrity (plan §3): the receiver is ready exactly when every push of the session
/// arrived once, in order, and `Ready` named their count. Any dropped, repeated or miscounted
/// frame leaves it unavailable, and frames of another session never change it.
///
/// Wrong-build falsifier: a receiver that accepted any `stream_seq` greater than the last would
/// turn ready after a dropped push.
#[test]
fn hegel_the_receiver_is_ready_only_after_an_intact_session() {
    let mut reach = ReachTracker::new(&[
        "intact_ready",
        "drop_fenced",
        "duplicate_fenced",
        "short_ready_fenced",
        "stale_ignored",
        "live_suffix_applied",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let chunks = case.draw(gs::integers::<u32>().min_value(1).max_value(4));
        let catch_up = case.draw(gs::integers::<u64>().max_value(6));
        let live = case.draw(gs::integers::<u64>().max_value(4));
        let fault = match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => Fault::None,
            1 if catch_up > 0 => Fault::DropPush,
            2 if catch_up > 0 => Fault::DuplicatePush,
            3 => Fault::ShortReady,
            _ => Fault::None,
        };
        let faulted_at = case.draw(
            gs::integers::<u64>()
                .min_value(1)
                .max_value(catch_up.max(1)),
        );

        let mut frames = Vec::new();
        for index in 0..chunks {
            frames.push(chunk(sync(), index, index + 1 == chunks));
        }
        for seq in 1..=catch_up {
            match fault {
                Fault::DropPush if seq == faulted_at => {}
                Fault::DuplicatePush if seq == faulted_at => {
                    frames.push(push(sync(), seq));
                    frames.push(push(sync(), seq));
                }
                Fault::None | Fault::DropPush | Fault::DuplicatePush | Fault::ShortReady => {
                    frames.push(push(sync(), seq));
                }
            }
            if case.draw(gs::booleans()) {
                frames.push(push(OTHER_SYNC.parse().unwrap(), seq));
            }
        }
        let named = match fault {
            Fault::ShortReady => catch_up + 1,
            Fault::None | Fault::DropPush | Fault::DuplicatePush => catch_up,
        };
        frames.push(ready(sync(), named));
        for seq in 1..=live {
            frames.push(push(sync(), catch_up + seq));
        }

        let mut feed = TicketAuthorityFeed::default();
        feed.begin(sync());
        let mut fenced = false;
        for frame in frames {
            match feed.receive(frame) {
                FeedReception::Stale => {
                    if !fenced {
                        reach.mark("stale_ignored");
                    }
                }
                FeedReception::Resync(FeedResyncCause::StreamGap { .. }) => fenced = true,
                FeedReception::Resync(cause) => panic!("unexpected resync: {cause:?}"),
                FeedReception::Refused(reason) => panic!("unexpected refusal: {reason:?}"),
                FeedReception::Applied { .. } => {
                    assert!(!fenced, "nothing applies after the session dropped");
                }
            }
        }
        match fault {
            Fault::None => {
                assert_eq!(
                    feed.status(),
                    FeedStatus::Ready {
                        applied_stream_seq: catch_up + live
                    }
                );
                reach.mark("intact_ready");
                if live > 0 {
                    reach.mark("live_suffix_applied");
                }
            }
            Fault::DropPush | Fault::DuplicatePush | Fault::ShortReady => {
                assert_eq!(feed.status(), FeedStatus::Unavailable, "{fault:?}");
                assert!(feed.ready_table().is_none());
                reach.mark(match fault {
                    Fault::DropPush => "drop_fenced",
                    Fault::DuplicatePush => "duplicate_fenced",
                    Fault::ShortReady | Fault::None => "short_ready_fenced",
                });
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(400))
    .run();
    reach.assert_all_reached();
}
