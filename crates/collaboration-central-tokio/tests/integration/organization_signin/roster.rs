//! Exercise the real private Unix listener and both independent SQLite stores.
use super::support::{A, B, Fixture, PublicLink, Result, org, post, signed, text};
use central_link_protocol::organization_roster_rpc::{
    MAX_ORGANIZATION_ROSTER_BODY_BYTES, ORGANIZATION_ROSTER_ROUTE as ROUTE,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
    StoreFailure,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt,
};

const ENTRY: &str = "private-mcp-portal";

async fn query(f: &Fixture, body: Value, status: u16) -> Result<Value> {
    let response = post(
        &f.client,
        ROUTE,
        body.to_string(),
        vec![("x-central-entry", ENTRY.into())],
    )
    .await?;
    if response.status != status {
        return Err(format!("expected {status} for {body}, got {}", response.status).into());
    }
    if status == 200 {
        response.value()
    } else if response.body.is_empty() {
        Ok(Value::Null)
    } else {
        Err(format!("roster returned a body with {status}").into())
    }
}
fn exists(id: &str) -> Value {
    json!({"operation":"organizationExists","organizationId":id})
}
fn list(cursor: Value, limit: u8) -> Value {
    json!({"operation":"listOrganizationIdsPage","cursor":cursor,"limit":limit})
}

#[tokio::test]
async fn roster_is_private_bounded_and_closed() {
    let f = Fixture::new().await.unwrap();
    assert_eq!(
        std::fs::metadata(&f.socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for headers in [vec![], vec![("x-central-entry", "wrong".into())]] {
        let response = post(&f.client, ROUTE, exists(A).to_string(), headers)
            .await
            .unwrap();
        assert_eq!((response.status, response.body), (403, vec![]));
    }
    let get = f
        .client
        .get(format!("http://central.local{ROUTE}"))
        .header("x-central-entry", ENTRY)
        .send()
        .await
        .unwrap();
    assert_eq!(get.status(), 405);
    assert!(get.bytes().await.unwrap().is_empty());
    for value in [
        list(Value::Null, 0),
        list(Value::Null, 26),
        list(json!("page-two"), 1),
        json!({"operation":"listOrganizationIdsPage","limit":1}),
        json!({"operation":"organizationExists","organizationId":A,"other":1}),
    ] {
        query(&f, value, 400).await.unwrap();
    }
    query(
        &f,
        json!("x".repeat(MAX_ORGANIZATION_ROSTER_BODY_BYTES)),
        413,
    )
    .await
    .unwrap();
    assert_eq!(
        query(&f, list(Value::Null, 25), 200).await.unwrap(),
        json!({"result":"organizationIdsPage","organizationIds":[],"nextCursor":null})
    );
    f.host.fixture_fleet_registry().set_roster_unavailable(true);
    query(&f, exists(A), 503).await.unwrap();
    let public = PublicLink::start(&f.host).await.unwrap();
    let response = reqwest::Client::new()
        .post(format!("{}{ROUTE}", public.origin))
        .header("x-central-entry", ENTRY)
        .json(&exists(A))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    public.close().await.unwrap();
    f.close().await.unwrap();
}

#[tokio::test]
async fn stamped_organization_cannot_reopen_after_registry_loss() {
    let mut f = Fixture::new().await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
    f.reopen().await.unwrap();
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], true);
    assert_eq!(f.digest(A).await.unwrap().status, 200);
    remove_roster_entry(&f).await.unwrap();
    f.reopen().await.unwrap();
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], false);
    assert!(matches!(
        f.host.central(&org(A).unwrap()).await,
        Err(StoreFailure::Unavailable)
    ));
    f.close().await.unwrap();
}

#[tokio::test]
async fn rostered_repair_replay_preserves_the_stamp_audit_and_membership() {
    let f = Fixture::new().await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], true);
    let before = f.snapshot().await.unwrap();
    assert_eq!(before.1.len(), 1);
    let replay = signed::first_statement(A, signed::NOW_SECONDS, 1).unwrap();
    assert_ne!(stamp, replay);
    assert_eq!(f.provision(A, &replay).await.unwrap().status, 200);
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], true);
    assert_eq!(f.snapshot().await.unwrap(), before);
    f.close().await.unwrap();
}

async fn remove_roster_entry(f: &Fixture) -> Result {
    let registry = f.host.fixture_fleet_registry();
    if registry.path() != f.root.path().join("kek_ledger.sqlite") {
        return Err("unexpected KEK ledger path".into());
    }
    let result = registry
        .storage()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "DELETE FROM organization_roster WHERE id = ?",
                    args: vec![text(A)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    if !matches!(result, BatchOutcome::Applied { .. }) {
        return Err("roster deletion did not remove one member".into());
    }
    let expected = org(A)?;
    let runtime = f.host.central(&expected).await?;
    let fence = collaboration_central_core::org_kek_fence::verify_stamped_organization_in_roster(
        runtime.runtime().statement_host(),
        registry.as_ref(),
        &expected,
    )
    .await;
    if fence
        != Err(
            collaboration_central_core::org_kek_fence::OrgKekFenceError::OrgNotInRoster {
                organization_id: expected,
            },
        )
    {
        return Err(format!("unexpected roster fence result: {fence:?}").into());
    }
    Ok(())
}

#[tokio::test]
async fn expired_stamp_requires_the_current_digest_before_renewal() {
    let mut f = Fixture::new().await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
    f.reopen().await.unwrap();
    f.clock
        .advance(std::time::Duration::from_secs(
            signed::LIFETIME_SECONDS.try_into().unwrap(),
        ))
        .await
        .unwrap();
    let now = f.clock_time();
    let before = f.snapshot().await.unwrap();
    let setup = signed::stamp(A, now).unwrap();
    assert_eq!(f.provision(A, &setup).await.unwrap().status, 409);
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], true);
    assert_eq!(f.snapshot().await.unwrap(), before);
    let digest = f.digest(A).await.unwrap();
    assert_eq!(digest.status, 200);
    assert_eq!(digest.value().unwrap()["digest"], signed::digest(&stamp));
    let replacement = signed::renewal(A, &stamp, now, 0).unwrap();
    assert_eq!(f.provision(A, &replacement).await.unwrap().status, 200);
    assert_eq!(query(&f, exists(A), 200).await.unwrap()["exists"], true);
    assert_eq!(f.snapshot().await.unwrap().1.len(), 2);
    assert_eq!(
        f.digest(A).await.unwrap().value().unwrap()["digest"],
        signed::digest(&replacement)
    );
    f.close().await.unwrap();
}

async fn check_model(
    f: &Fixture,
    model: &BTreeMap<&str, String>,
    limit: u8,
    coverage: &mut BTreeSet<&'static str>,
) -> Result {
    for id in [A, B] {
        let stamped = f
            .rows(
                id,
                "SELECT id,organization_statement FROM signin_organization_identity",
                vec![],
            )
            .await?;
        let expected: Vec<_> = model
            .get(id)
            .map(|stamp| vec![text(id), text(stamp)])
            .into_iter()
            .collect();
        assert_eq!(stamped, expected);
        let member = model.contains_key(id);
        assert_eq!(
            query(f, exists(id), 200).await?,
            json!({"result":"organizationExists","organizationId":id,"exists":member})
        );
        coverage.insert(if member { "present" } else { "absent" });
    }
    let mut cursor = Value::Null;
    let mut seen = Vec::new();
    loop {
        let page = query(f, list(cursor.clone(), limit), 200).await?;
        let items = page
            .get("organizationIds")
            .and_then(Value::as_array)
            .ok_or("missing roster IDs")?;
        assert!(items.len() <= usize::from(limit));
        seen.extend(items.iter().cloned());
        assert!(seen.len() <= model.len());
        let next = page.get("nextCursor").ok_or("missing next cursor")?;
        assert_eq!(next.is_null(), seen.len() == model.len());
        if next.is_null() {
            break;
        }
        assert!(!items.is_empty());
        assert_ne!(&cursor, next);
        cursor = next.clone();
        coverage.insert("multi-page");
    }
    assert_eq!(seen, model.keys().map(|id| json!(id)).collect::<Vec<_>>());
    Ok(())
}

#[test]
fn generated_provisioning_histories_keep_stamps_in_the_registry() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut generated_coverage = BTreeSet::new();
    hegel::Hegel::new(|tc| {
        runtime.block_on(async {
            let f = Fixture::new().await.unwrap();
            let mut model = BTreeMap::<&str, String>::new();
            let mut pending_outage = BTreeSet::new();
            let registry = f.host.fixture_fleet_registry();
            for index in 0..tc.draw(gs::integers::<u8>().min_value(10).max_value(18)) {
                let id = if tc.draw(gs::booleans()) { A } else { B };
                let action = tc.draw(gs::integers::<u8>().max_value(4));
                let outage = tc.draw(gs::booleans());
                let limit = if tc.draw(gs::booleans()) {
                    1
                } else {
                    tc.draw(gs::integers::<u8>().min_value(1).max_value(25))
                };
                let now = signed::NOW_SECONDS;
                let existing = model.get(id);
                let initial = signed::stamp(id, now).unwrap();
                let stamp = match (action, existing) {
                    (0, _) => signed::tamper_signature(&initial).unwrap(),
                    (2, Some(old)) => old.to_owned(),
                    (4, _) => {
                        // No setup step offers this predecessor, even on an empty store.
                        let missing = signed::stamp(id, now - 1).unwrap();
                        signed::renewal(id, &missing, now, 30).unwrap()
                    }
                    (3, Some(old)) => signed::renewal(id, old, now, i64::from(index) + 5).unwrap(),
                    (1, None) if !outage => signed::stamp(id, now + 1).unwrap(),
                    _ => initial,
                };
                registry.set_roster_unavailable(outage);
                let response = f.provision(id, &stamp).await.unwrap();
                registry.set_roster_unavailable(false);
                let (expected, bin) = if action == 0 {
                    (422, "invalid")
                } else if action == 4 {
                    (409, "stale")
                } else if outage {
                    (503, "outage")
                } else if existing.is_none() {
                    (200, "initialize")
                } else if action == 1 || existing == Some(&stamp) {
                    (200, "replay")
                } else {
                    (200, "replace")
                };
                assert_eq!(response.status, expected, "step {index} {bin}");
                if expected == 503 {
                    pending_outage.insert(id);
                } else if expected == 200 {
                    if pending_outage.remove(id) {
                        generated_coverage.insert("outage-retry");
                    }
                    if bin != "replay" {
                        model.insert(id, stamp);
                    }
                }
                check_model(&f, &model, limit, &mut generated_coverage)
                    .await
                    .unwrap();
                generated_coverage.insert(bin);
            }
            f.close().await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(24).seed(Some(182)))
    .run();
    eprintln!("generated_coverage {generated_coverage:?}");
    for bin in [
        "stale",
        "invalid",
        "initialize",
        "replace",
        "replay",
        "outage",
        "outage-retry",
        "present",
        "absent",
        "multi-page",
    ] {
        assert!(generated_coverage.contains(bin), "unreached {bin}");
    }
}
