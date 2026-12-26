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
    assert_eq!(
        f.person::<ListMachineHarnessSnapshotsRpc>(&owner(), list(None))
            .await,
        ListMachineHarnessSnapshotsReply::Page {
            snapshots: vec![],
            next: None
        }
    );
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

#[tokio::test]
async fn snapshot_pages_skip_damage_without_stopping_or_repeating() {
    for damaged in ["claude", "codex", "cursor"] {
        let f = Fixture::ready().await;
        let mut expected = Vec::new();
        for tag in ["claude", "codex", "cursor"] {
            let row = snapshot(tag, 1);
            if tag != damaged {
                expected.push(row.harness);
            }
            assert_eq!(publish(&f, row).await, ResultWire::Accepted {});
        }
        let result =
            sqlx::query("UPDATE machine_harness_snapshots SET snapshot_json='{}' WHERE harness=?")
                .bind(damaged)
                .execute(&mut f.db("central").await)
                .await
                .unwrap();
        assert_eq!(result.rows_affected(), 1);
        for machine_id in [None, Some(target().machine_id)] {
            let mut after = None;
            for (index, kind) in expected.iter().enumerate() {
                let request = ListMachineHarnessSnapshots {
                    operation_id: parse(json!(id(78))),
                    machine_id: machine_id.clone(),
                    harness: None,
                    after,
                    limit: 1u16.try_into().unwrap(),
                };
                let ListMachineHarnessSnapshotsReply::Page { snapshots, next } = f
                    .person::<ListMachineHarnessSnapshotsRpc>(&owner(), request)
                    .await
                else {
                    panic!("expected snapshots")
                };
                let [row] = snapshots.as_slice() else {
                    panic!("expected one readable snapshot")
                };
                assert_eq!(row.harness, *kind);
                assert_eq!(next, (index + 1 < expected.len()).then(|| row.cursor()));
                after = next;
            }
        }
        f.close().await;
    }
}

#[tokio::test]
async fn released_central_0_1_254_keeps_enrollment_and_workspace_access_through_0043() {
    keeps_enrollment_and_workspace_access(37).await;
}

#[tokio::test]
async fn released_central_0_1_256_keeps_enrollment_and_workspace_access_through_0043() {
    keeps_enrollment_and_workspace_access(40).await;
}

/// `last` is the last migration of the release that filled the store.
async fn keeps_enrollment_and_workspace_access(last: i64) {
    use fleet_storage_schema::workspace_migrations::released_central_migrator;
    let prior = Fixture::open(
        tempfile::tempdir().unwrap(),
        released_central_migrator(last),
    );
    prior.seed().await;
    assert_eq!(
        prior
            .scalar("SELECT max(version) FROM _sqlx_migrations")
            .await,
        last
    );
    prior.close().await;

    let f = Fixture::open(prior.root, central_migrator());
    assert_eq!(
        f.scalar("SELECT count(*) FROM _sqlx_migrations WHERE version IN (38,39,40,41,42,43)")
            .await,
        6
    );
    assert_eq!(
        f.register(key(7)).await,
        RegisterMachineHandoffKeyReply::Accepted {}
    );
    let mut expected = snapshot("codex", 1);
    assert_eq!(publish(&f, expected.clone()).await, ResultWire::Accepted {});
    assert_eq!(
        publish(&f, snapshot("claude", 1)).await,
        ResultWire::Accepted {}
    );
    let damaged = sqlx::query(
        "UPDATE machine_harness_snapshots SET snapshot_json='{}' WHERE harness='claude'",
    )
    .execute(&mut f.db("central").await)
    .await
    .unwrap();
    assert_eq!(damaged.rows_affected(), 1);
    expected.handoff_key = Some(key(7));
    let list = ListMachineHarnessSnapshots {
        operation_id: parse(json!(id(78))),
        machine_id: Some(target().machine_id),
        harness: None,
        after: None,
        limit: 1u16.try_into().unwrap(),
    };
    assert_eq!(
        f.person::<ListMachineHarnessSnapshotsRpc>(&owner(), list)
            .await,
        ListMachineHarnessSnapshotsReply::Page {
            snapshots: vec![expected.clone()],
            next: None
        }
    );
    // The machine owner is also a workspace manager. Membership alone
    // does not entitle the other member to the owner's account data.
    for (member, visible) in [(5, vec![expected]), (8, vec![])] {
        let usage = ReadWorkspaceHarnessUsage {
            operation_id: parse(json!(id(79))),
            workspace_id: id(6).parse().unwrap(),
            after: None,
            limit: 1u16.try_into().unwrap(),
        };
        assert_eq!(
            f.person::<ReadWorkspaceHarnessUsageRpc>(&account(member, "app", 0), usage)
                .await,
            ReadWorkspaceHarnessUsageReply::Page {
                snapshots: visible,
                next: None
            }
        );
    }
    f.close().await;
}

/// A snapshot that is stored in exactly `bytes`, sent with the key that is taken off first.
fn sized(revision: u32, bytes: usize) -> MachineHarnessSnapshotWire {
    let make = |padding: usize| -> MachineHarnessSnapshotWire {
        let mut body = serde_json::to_value(snapshot("codex", revision)).unwrap();
        body["profiles"] = json!([{
            "profileId": id(90), "principalSlotId": null, "label": "one", "harness": "codex",
            "ownerPersonId": id(5), "authMethod": "oauth",
            "extensionDiscoveries": [{
                "workspaceId": id(6), "bundleRevision": 1, "writtenState": "projected",
                "discoveryStatus": "unchecked", "expectedSkillNames": ["demo"],
                "discoveredSkillNames": [], "missingSkillNames": ["demo"],
                "observedAtMs": null, "errorCode": "x".repeat(padding),
            }],
            "adminStatus": "enabled", "healthState": "healthy",
            "principalState": "authenticated", "runtimeState": "ready",
            "creditPolicy": "disallow", "creditsSummary": { "kind": "none" },
            "creditsBlockedByPolicy": false, "weeklyQuotaFloorBps": null, "windows": [],
            "ineligibilityReason": null,
            "load": {
                "activeSessions": 0, "inFlightReservations": 0, "fiveMinLoadUnits": 0,
                "runRateBpsPerHour": null, "confidence": "unknown",
            },
        }]);
        parse(body)
    };
    let encoded =
        |snapshot: &MachineHarnessSnapshotWire| serde_json::to_vec(snapshot).unwrap().len();
    let mut sized = make(bytes - encoded(&make(0)));
    assert_eq!(encoded(&sized), bytes);
    sized.handoff_key = Some(key(7));
    sized
}

#[tokio::test]
async fn a_snapshot_of_exactly_the_limit_is_kept_and_one_byte_more_is_refused() {
    let f = Fixture::ready().await;
    assert_eq!(
        publish(&f, sized(1, MAX_HARNESS_SNAPSHOT_BYTES)).await,
        ResultWire::Accepted {}
    );
    assert_eq!(
        publish(&f, sized(2, MAX_HARNESS_SNAPSHOT_BYTES + 1)).await,
        ResultWire::Refused {
            reason: PublishMachineHarnessSnapshotRefusal::InvalidSnapshot {},
        }
    );
    let (revision, bytes) = (
        "SELECT snapshot_revision FROM machine_harness_snapshots",
        "SELECT length(CAST(snapshot_json AS BLOB)) FROM machine_harness_snapshots",
    );
    assert_eq!(f.scalar(revision).await, 1);
    assert_eq!(
        f.scalar(bytes).await,
        i64::try_from(MAX_HARNESS_SNAPSHOT_BYTES).unwrap()
    );
    f.close().await;
}
