use super::*;
use hegel::generators as gs;
use workspace_ids::WorkspaceId;

const MACHINE: &str = "019f0000-0000-7000-8000-00000000c001";
const PERSON: &str = "019f0000-0000-7000-8000-00000000c002";
const OTHER: &str = "019f0000-0000-7000-8000-00000000c003";
const SYNC: &str = "019f0000-0000-7000-8000-00000000c004";

fn person(id: &str, revision: i64) -> AuthorityFloor {
    AuthorityFloor::Person {
        person_id: id.parse().unwrap(),
        revision,
        admits: true,
    }
}
fn membership(id: &str, workspace_id: WorkspaceId) -> AuthorityFloor {
    AuthorityFloor::Membership {
        person_id: id.parse().unwrap(),
        workspace_id,
        workspace_auth_epoch: 1,
        reads_sessions: true,
    }
}
fn allowance(workspace_id: WorkspaceId) -> AuthorityFloor {
    AuthorityFloor::Allowance {
        workspace_id,
        allowance_generation: 3,
        active: true,
    }
}
fn push(hub: &AuthorityProjectionHub, floor: AuthorityFloor) {
    hub.observe(AuthorityChange::Push(&AuthorityDelta::Floor { floor }));
}

async fn next(feed: &mut AuthoritySubscription) -> Frame {
    tokio::select! {biased;
        frame = feed.next() => frame,
        () = std::future::ready(()) => panic!("expected a buffered authority frame"),
    }
}

#[test]
fn hegel_filtered_history_counts_only_this_person_and_fences_on_loss_or_overflow() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut reach = [0usize; 5];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let overlap = case.draw(gs::integers::<u16>().max_value(12));
        let live = case.draw(gs::integers::<u16>().max_value(12));
        let ending = case.draw(gs::integers::<u8>().max_value(2));
        let revision = case.draw(gs::integers::<i64>());
        let hub = AuthorityProjectionHub::new(MACHINE.parse().unwrap(), PERSON.parse().unwrap());
        let mut table = TicketAuthorityTable::default();
        table.apply_floor(&person(PERSON, revision));
        table.apply_floor(&person(OTHER, 99));
        hub.observe(AuthorityChange::Ready {
            table: &table,
            durable_seq: 5,
        });
        let mut stream = hub
            .subscribe(MACHINE.parse().unwrap(), SYNC.parse().unwrap())
            .unwrap();
        let mut expected = Vec::new();
        for i in 0..overlap {
            let own = case.draw(gs::booleans());
            let floor = person(if own { PERSON } else { OTHER }, i64::from(i));
            push(&hub, floor.clone());
            if own {
                expected.push(floor);
            }
        }
        runtime.block_on(async {
            let Frame::SyncChunk { frame } = next(&mut stream).await else {
                panic!()
            };
            assert_eq!(frame.floors, [person(PERSON, revision)]);
            assert!(frame.is_last_chunk);
            let mut seq = 0;
            for floor in expected {
                seq += 1;
                let Frame::Push { frame } = next(&mut stream).await else {
                    panic!()
                };
                assert_eq!(frame.stream_seq, seq);
                assert_eq!(frame.delta, AuthorityDelta::Floor { floor });
                reach[0] += 1;
            }
            let Frame::Ready { frame } = next(&mut stream).await else {
                panic!()
            };
            assert_eq!((frame.last_stream_seq, frame.ready_durable_seq), (seq, 5));
            for i in 0..live {
                push(&hub, person(OTHER, 100));
                let floor = person(PERSON, i64::from(i));
                push(&hub, floor.clone());
                seq += 1;
                let Frame::Push { frame } = next(&mut stream).await else {
                    panic!()
                };
                assert_eq!(
                    (frame.stream_seq, frame.delta),
                    (seq, AuthorityDelta::Floor { floor })
                );
                reach[1] += 1;
            }
            if ending == 0 {
                hub.observe(AuthorityChange::Unavailable);
            } else {
                for n in 0..256 {
                    push(&hub, person(PERSON, n));
                }
                assert!(!stream.fence.is_cancelled());
                if ending == 1 {
                    push(&hub, person(PERSON, 256));
                } else {
                    hub.observe(AuthorityChange::Unavailable);
                }
            }
            assert_eq!(next(&mut stream).await, stream.unavailable());
            reach[2 + usize::from(ending)] += 1;
        });
    })
    .settings(hegel::Settings::new().test_cases(1000))
    .run();
    eprintln!("authority catch-up, live, loss, overflow, loss while full: {reach:?}");
    assert!(reach.iter().all(|n| *n > 0));
}

#[tokio::test]
async fn newly_visible_workspace_receives_its_existing_allowance_and_no_others() {
    let hub = AuthorityProjectionHub::new(MACHINE.parse().unwrap(), PERSON.parse().unwrap());
    let mut table = TicketAuthorityTable::default();
    let workspace: WorkspaceId = SYNC.parse().unwrap();
    table.apply_floor(&membership(OTHER, workspace.clone()));
    table.apply_floor(&allowance(workspace.clone()));
    table.apply_floor(&allowance(OTHER.parse().unwrap()));
    hub.observe(AuthorityChange::Ready {
        table: &table,
        durable_seq: 3,
    });
    let mut stream = hub
        .subscribe(MACHINE.parse().unwrap(), SYNC.parse().unwrap())
        .unwrap();
    assert!(matches!(next(&mut stream).await,Frame::SyncChunk{frame} if frame.floors.is_empty()));
    let own = membership(PERSON, workspace.clone());
    push(&hub, own.clone());
    for expected in [own, allowance(workspace)] {
        let Frame::Push { frame } = next(&mut stream).await else {
            panic!()
        };
        assert_eq!(frame.delta, AuthorityDelta::Floor { floor: expected });
    }
    assert!(matches!(next(&mut stream).await,Frame::Ready{frame} if frame.last_stream_seq == 2));
}

#[tokio::test]
async fn large_snapshot_keeps_keys_only_on_page_zero() {
    let mut table = TicketAuthorityTable::default();
    for i in 0..1025 {
        let id = format!("019f0000-0000-7000-8000-{i:012x}").parse().unwrap();
        table.apply_floor(&membership(PERSON, id));
    }
    let key = PublishedTicketKey {
        kid: OTHER.parse().unwrap(),
        lifecycle: PublishedKeyState::Grace,
        public_key: URL_SAFE_NO_PAD.encode([7; 1952]),
    };
    table
        .apply_published_keys(std::slice::from_ref(&key))
        .unwrap();
    let hub = AuthorityProjectionHub::new(MACHINE.parse().unwrap(), PERSON.parse().unwrap());
    hub.observe(AuthorityChange::Ready {
        table: &table,
        durable_seq: 9,
    });
    let mut stream = hub
        .subscribe(MACHINE.parse().unwrap(), SYNC.parse().unwrap())
        .unwrap();
    let mut seen = Vec::new();
    for index in 0..3 {
        let chunk = next(&mut stream).await;
        assert!(serde_json::to_vec(&chunk).unwrap().len() <= 200_000);
        let Frame::SyncChunk { frame } = chunk else {
            panic!()
        };
        assert_eq!(
            (frame.chunk_index, frame.is_last_chunk, frame.snapshot_seq),
            (index, index == 2, 9)
        );
        assert!(frame.floors.len() <= 512);
        assert_eq!(
            frame.ticket_keys,
            if index == 0 {
                vec![key.clone()]
            } else {
                vec![]
            }
        );
        seen.extend(frame.floors);
    }
    assert_eq!(seen, table.floors().collect::<Vec<_>>());
}

#[test]
fn hegel_slow_snapshot_fences_independently_and_fresh_sync_replaces_it() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut reach = [0usize; 3];
    hegel::Hegel::new(|tc: hegel::TestCase| {
        let count = tc.draw(gs::integers::<u16>().min_value(255).max_value(257));
        let revision = tc.draw(gs::integers::<i64>());
        let hub = AuthorityProjectionHub::new(MACHINE.parse().unwrap(), PERSON.parse().unwrap());
        let mut table = TicketAuthorityTable::default();
        hub.observe(AuthorityChange::Ready {
            table: &table,
            durable_seq: 3,
        });
        let subscribe = |id: &str| {
            hub.subscribe(MACHINE.parse().unwrap(), id.parse().unwrap())
                .unwrap()
        };
        let mut slow = subscribe(SYNC);
        let mut fast = subscribe(OTHER);
        runtime.block_on(async {
            assert!(matches!(next(&mut fast).await, Frame::SyncChunk { .. }));
            assert!(matches!(next(&mut fast).await, Frame::Ready { .. }));
            for i in 1..=count {
                push(&hub, person(PERSON, i64::from(i)));
                let Frame::Push { frame } = next(&mut fast).await else {
                    panic!()
                };
                assert_eq!(frame.sync_id.as_str(), OTHER);
                assert_eq!(frame.stream_seq, u64::from(i));
                // The next step consumes a different event even under Tokio's cooperative budget.
                tokio::task::yield_now().await;
            }
            if count > 256 {
                assert_eq!(next(&mut slow).await, slow.unavailable());
            } else {
                assert!(matches!(next(&mut slow).await, Frame::SyncChunk { .. }));
            }
            table.apply_floor(&person(PERSON, revision));
            hub.observe(AuthorityChange::Ready {
                table: &table,
                durable_seq: 4,
            });
            assert_eq!(next(&mut fast).await, fast.unavailable());
            assert_eq!(next(&mut slow).await, slow.unavailable());
            let mut fresh = subscribe(SYNC);
            let Frame::SyncChunk { frame } = next(&mut fresh).await else {
                panic!()
            };
            assert_eq!(frame.floors, [person(PERSON, revision)]);
            reach[usize::from(count - 255)] += 1;
        });
    })
    .settings(hegel::Settings::new().test_cases(100))
    .run();
    eprintln!("queued while snapshot pending, 255/256/257: {reach:?}");
    assert!(reach.iter().all(|n| *n > 0));
}
