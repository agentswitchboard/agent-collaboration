//! Walk real workspace pages against a fixture-owned order and set of known creators.
use super::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
};
use hegel::generators as gs;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn cursor_walk_keeps_every_thread_and_only_known_creators() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let fixture = runtime.block_on(Fixture::new());
    let (area, threads, actors) = runtime.block_on(async {
        let area = fixture.area(6000).await;
        let mut threads = Vec::new();
        let mut actors = Vec::new();
        for index in 0..10 {
            let thread = fixture.thread(6001 + index, area.clone()).await;
            threads.push(thread);
            let (_, actor) = fixture.bind_fixture_session(workspace_ids::SessionRef {
                machine_id: fixture.caller.caller().machine_id().clone(),
                session_id: format!("creator-{index}").parse().unwrap(),
            }, &fixture.workspace).await;
            actors.push(actor);
        }
        let owner = fixture.host.central(fixture.caller.organization_id()).await.unwrap();
        let mut statements = Vec::new();
        for (serial, kind) in [(9000, "person"), (9001, "session"), (9002, "workspace_bot"), (9003, "person")] {
            statements.push(GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO actor_identities(actor_id, actor_kind, created_at, updated_at) VALUES (?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
                    args: vec![text(id::<m::ActorIdentityId>(serial)), text(kind)],
                },
                expect: RowExpectation::Exactly(1),
            });
        }
        statements.push(GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO actor_persons(actor_id, person_id, created_at, updated_at) VALUES (?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
                args: vec![text(id::<m::ActorIdentityId>(9000)), text(id::<m::PersonId>(9010))],
            },
            expect: RowExpectation::Exactly(1),
        });
        assert!(matches!(owner.runtime().statement_host().run_batch(StatementBatch { statements, alarm: AlarmUpdate::Unchanged }).await.unwrap(), BatchOutcome::Applied { .. }));
        (area, threads, actors)
    });
    let reach: [AtomicUsize; 10] = std::array::from_fn(|_| AtomicUsize::new(0));
    hegel::Hegel::new(|case: hegel::TestCase| {
        let newest = case.draw(gs::booleans());
        let order = if newest {
            m::ListOrder::NewestFirst
        } else {
            m::ListOrder::OldestFirst
        };
        let limit = if case.draw(gs::booleans()) {
            case.draw(gs::integers::<u16>().min_value(1).max_value(10))
        } else {
            case.draw(gs::integers::<u16>().min_value(1))
        };
        // Include uniform pages and repeated actors as well as arbitrary mixtures.
        let mode = case.draw(gs::integers::<u8>().max_value(2));
        let mut expected = Vec::new();
        for thread in &threads {
            let index = case.draw(gs::integers::<usize>().max_value(actors.len() - 1));
            let known = mode == 0 || (mode == 2 && case.draw(gs::booleans()));
            let actor = if known {
                if case.draw(gs::booleans()) {
                    actors[index].clone()
                } else {
                    id(9000)
                }
            } else {
                match case.draw(gs::integers::<u8>().max_value(3)) {
                    0 => id(8000 + u32::try_from(index).unwrap()),
                    1 => id(9001),
                    2 => id(9002),
                    _ => id(9003),
                }
            };
            expected.push((thread.clone(), actor, known));
        }
        runtime.block_on(async {
            let owner = fixture
                .host
                .central(fixture.caller.organization_id())
                .await
                .unwrap();
            let statements = expected
                .iter()
                .map(|(thread, creator, _)| GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE workspace_threads SET creator=? WHERE thread_id=?",
                        args: vec![text(creator), text(thread)],
                    },
                    expect: RowExpectation::Exactly(1),
                })
                .collect();
            assert!(matches!(
                owner
                    .runtime()
                    .batch_workspace(
                        &fixture.workspace,
                        StatementBatch {
                            statements,
                            alarm: AlarmUpdate::Unchanged,
                        }
                    )
                    .await
                    .unwrap(),
                BatchOutcome::Applied { .. }
            ));
            if newest {
                expected.reverse();
            }
            let mut cursor = Some(m::ListCursor::start(order));
            let mut walked = Vec::new();
            for chunk in expected.chunks(usize::from(limit)) {
                let reply = fixture
                    .call(
                        0,
                        m::WorkspaceOperation::List {
                            query: m::ListQuery::Threads {
                                area_id: Some(area.clone()),
                                followed_only: false,
                            },
                            cursor: cursor.expect("premature end of history"),
                            limit: limit.try_into().unwrap(),
                        },
                    )
                    .await;
                let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, next_cursor }) =
                    reply.result
                else {
                    panic!("lost page: {:?}", reply.result);
                };
                assert_eq!(items.len(), chunk.len());
                for (item, (thread_id, creator, _)) in items.iter().zip(chunk) {
                    let m::ItemView::Thread { thread, .. } = item else {
                        panic!("wrong kind")
                    };
                    assert_eq!((&thread.thread_id, &thread.creator), (thread_id, creator));
                    walked.push(thread.thread_id.clone());
                }
                let names: BTreeSet<_> =
                    chunk.iter().filter(|row| row.2).map(|row| &row.1).collect();
                assert_eq!(reply.actors.len(), names.len());
                assert_eq!(
                    reply
                        .actors
                        .iter()
                        .map(|view| &view.actor_identity_id)
                        .collect::<BTreeSet<_>>(),
                    names
                );
                cursor = next_cursor;
            }
            assert!(cursor.is_none());
            assert_eq!(
                walked,
                expected.iter().map(|row| row.0.clone()).collect::<Vec<_>>()
            );
            for (slot, serial) in [9000, 9001, 9002, 9003].into_iter().enumerate() {
                if expected
                    .iter()
                    .any(|row| row.1 == id::<m::ActorIdentityId>(serial))
                {
                    reach[6 + slot].fetch_add(1, Ordering::Relaxed);
                }
            }
            let total = expected.iter().filter(|row| row.2).count();
            let group = if total == 0 {
                0
            } else if total == threads.len() {
                1
            } else {
                2
            };
            reach[group].fetch_add(1, Ordering::Relaxed);
            reach[3 + usize::from(newest)].fetch_add(1, Ordering::Relaxed);
            if usize::from(limit) < expected.len() {
                reach[5].fetch_add(1, Ordering::Relaxed);
            }
        });
    })
    .settings(hegel::Settings::new().test_cases(100))
    .run();
    runtime.block_on(fixture.host.close());
    eprintln!(
        "generated walks unknown/known/mixed/oldest/newest/continued/person/gone-session/bot/gone-person: {reach:?}"
    );
    assert!(reach.into_iter().all(|count| count.into_inner() > 0));
}

#[tokio::test]
async fn workspace_request_propagates_alarm_publication_failures_from_both_lookups() {
    use central_storage::{AlarmPublicationFailure, StoreFailure};
    use fleet_runtime::WorkspaceReadStage;
    let f = Fixture::new().await;
    let area = f.area(6400).await;
    let thread = f.thread(6401, area).await;
    let owner = f.host.central(f.caller.organization_id()).await.unwrap();
    let request = m::WorkspaceRequest {
        request_id: None,
        workspace_id: Some(f.workspace.clone()),
        operation: m::WorkspaceOperation::Show {
            item: m::ItemRef::Thread(thread),
        },
    };
    for stage in [WorkspaceReadStage::Identity, WorkspaceReadStage::Standing] {
        let error = StoreFailure::AlarmUnpublishable {
            reason: AlarmPublicationFailure::ClockUnavailable,
        };
        owner
            .runtime()
            .test_faults()
            .arm_workspace_failure(stage, error.clone());
        assert_eq!(f.host.request(&f.caller, request.clone()).await, Err(error));
        let recovered = f.host.request(&f.caller, request.clone()).await.unwrap();
        assert_eq!(recovered.actors.len(), 1);
    }
    f.host.close().await;
}
