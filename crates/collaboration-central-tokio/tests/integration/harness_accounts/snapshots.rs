use super::*;
use PublishMachineHarnessSnapshotReply as ResultWire;
fn snapshot(harness: &str, revision: u32) -> MachineHarnessSnapshotWire {
    parse(
        json!({"machineId":id(2),"enrollmentId":id(3),"routerRunId":id(4),"harness":harness,"snapshotRevision":revision.to_string(),"observedAtMs":NOW,"handoffKey":null,"profiles":[],
    "exhaustion":{"exhaustionEpisodeStateTag":"available","earliestResetAtMs":null,"timeUntilEarliestResetMs":null,"usableCount":0,"blockedCount":0,"blockedWithCreditsCount":0,"reasons":[]}}),
    )
}
async fn publish(f: &Fixture, snapshot: MachineHarnessSnapshotWire) -> ResultWire {
    f.machine::<PublishMachineHarnessSnapshotRpc>(PublishMachineHarnessSnapshot { snapshot })
        .await
}
#[tokio::test]
async fn monotonic_live_runs_owner_isolation_and_corruption() {
    let f = Fixture::ready().await;
    for (n, ok) in [(3, true), (2, false), (3, false), (5, true)] {
        let reply = publish(&f, snapshot("codex", n)).await;
        assert_eq!(
            reply,
            if ok {
                ResultWire::Accepted {}
            } else {
                ResultWire::Refused {
                    reason: PublishMachineHarnessSnapshotRefusal::StaleSnapshot {},
                }
            }
        );
    }
    assert_eq!(
        publish(&f, snapshot("claude", 1)).await,
        ResultWire::Accepted {}
    );
    let mut new = target();
    new.router_run_id = parse(json!(id(7)));
    *f.mac.live.lock().unwrap() = Some(new.clone());
    let mut fresh = snapshot("codex", 1);
    fresh.router_run_id = new.router_run_id;
    assert_eq!(publish(&f, fresh).await, ResultWire::Accepted {});
    assert!(matches!(
        publish(&f, snapshot("codex", 9)).await,
        ResultWire::Refused { .. }
    ));
    let list = |machine: Option<String>| {
        parse(
            json!({"operationId":id(78),"machineId":machine,"after":null,"limit":10,"harness":null}),
        )
    };
    for (person, n) in [(5, 2), (8, 0), (9, 0)] {
        for machine in [None, Some(id(2))] {
            let ListMachineHarnessSnapshotsReply::Page { snapshots, next } = f
                .person::<ListMachineHarnessSnapshotsRpc>(&account(person, "app", 0), list(machine))
                .await
            else {
                panic!("expected owner-filtered page")
            };
            assert!(next.is_none());
            assert_eq!(snapshots.len(), n);
            assert!(snapshots.iter().all(|s| s.handoff_key == Some(key(7))));
            if person == 5 {
                assert_eq!(snapshots[0].harness, HarnessAccountKindWire::Claude);
                assert_eq!(snapshots[1].harness, HarnessAccountKindWire::Codex);
            }
        }
    }
    sqlx::query("UPDATE machine_harness_snapshots SET snapshot_json='{}'")
        .execute(&mut f.db("central").await)
        .await
        .unwrap();
    assert!(matches!(
        f.invoke::<ListMachineHarnessSnapshotsRpc>(&owner(), list(None))
            .await
            .unwrap(),
        TypedCallResult::Refused {
            reason: central_link_protocol::LinkCallRefusal::CentralFault
        }
    ));
    f.close().await;
}

#[test]
fn page_cursor_advances_across_concurrent_inserts() {
    use hegel::generators as gs;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let f = rt.block_on(Fixture::ready());
    let mut reached = ReachTracker::default();
    let mut db = rt.block_on(f.db("central"));
    hegel::Hegel::new(|case| {
        let limit = case.draw(gs::integers::<u16>().min_value(1).max_value(5));
        let who = if case.draw(gs::booleans()) { 5 } else { 8 };
        let seed = case.draw(gs::integers::<u32>().min_value(1).max_value(1_000_000));
        rt.block_on(async {
            sqlx::query("DELETE FROM machine_harness_snapshots")
                .execute(&mut db)
                .await
                .unwrap();
            let mut expected = Vec::new();
            for harness in ["antigravity", "claude", "codex", "cursor"] {
                let row = snapshot(harness, seed);
                if who == 5 {
                    expected.push(row.harness);
                }
                assert_eq!(publish(&f, row).await, ResultWire::Accepted {});
            }
            let mut after = None;
            let mut got = Vec::new();
            let mut inserted = false;
            loop {
                let req = ReadWorkspaceHarnessUsage {
                    workspace_id: id(6).parse().unwrap(),
                    operation_id: parse(json!(id(33))),
                    limit: limit.try_into().unwrap(),
                    after,
                };
                let page = f
                    .person::<ReadWorkspaceHarnessUsageRpc>(&account(who, "app", 0), req)
                    .await;
                assert!(serde_json::to_vec(&page).unwrap().len() <= MACHINE_PAGE_BODY_BUDGET_BYTES);
                let ReadWorkspaceHarnessUsageReply::Page { snapshots, next } = page else {
                    panic!("expected usage")
                };
                if who != 5 {
                    assert!(snapshots.is_empty() && next.is_none());
                    break;
                }
                assert!(!snapshots.is_empty() && snapshots.len() <= usize::from(limit));
                got.extend(snapshots.iter().map(|s| s.harness));
                assert!(got.len() <= expected.len());
                if next.is_none() {
                    break;
                }
                assert_eq!(next, snapshots.last().map(|s| s.cursor()));
                if !inserted {
                    let later = snapshot("grok", seed);
                    expected.push(later.harness);
                    assert_eq!(publish(&f, later).await, ResultWire::Accepted {});
                    inserted = true;
                }
                after = next;
            }
            assert_eq!(got, expected);
            reached.hit(if inserted { "insert" } else { "single page" });
            reached.hit(if who == 5 { "owner" } else { "member" });
            reached.cases += 1;
        });
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reached.check("P25", &["insert", "owner", "member"]);
    rt.block_on(f.close());
}
