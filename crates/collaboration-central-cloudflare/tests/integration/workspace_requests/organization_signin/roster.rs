//! End-to-end roster calls through the built private Worker and global object.
use super::{
    support::{DIGEST, Fixture, ORG, PROVISION},
    ticket_authority_edges::ticket_keks,
};
use central_link_protocol::organization_roster_rpc::{
    MAX_ORGANIZATION_ROSTER_BODY_BYTES, ORGANIZATION_ROSTER_ROUTE as ROUTE,
};
use collaboration_central_conformance::signin_fixtures::{self as signed, NOW_SECONDS};
use reqwest::{Client, Method};
use serde_json::{Value, json};

fn client() -> reqwest::Result<Client> {
    crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()
}
fn exists(id: &str) -> Value {
    json!({"operation":"organizationExists","organizationId":id})
}
fn page(cursor: Value, limit: u8) -> Value {
    json!({"operation":"listOrganizationIdsPage","cursor":cursor,"limit":limit})
}

async fn control(f: &Fixture, op: &str, body: Value) -> reqwest::Result<bool> {
    let response = client()?
        .post(format!(
            "{}/test-support/ticket-custody/ledger/{op}",
            f.host.public_origin()
        ))
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    response.json::<bool>().await
}

#[tokio::test]
async fn private_link_strips_headers_and_the_global_object_refuses_unmarked_calls() {
    let f = Fixture::new().await;
    let public = f.host.public_origin();
    let http = client().unwrap();
    let forged = http
        .post(format!("{public}{ROUTE}"))
        .header("x-central-entry", "private-mcp-portal")
        .header("x-kek-ledger-target", "global")
        .json(&exists(ORG))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 404);
    for path in [
        "/reserve",
        "/record-provisioned-organization",
        "/organization-exists",
        "/raise-write-floor",
        "/write-floor",
        "/reservations-committed",
        "/test/set-unavailable",
        "/internal/organization-roster/",
    ] {
        assert_eq!(
            f.post_bytes(path, &exists(ORG), &[]).await,
            (404, vec![]),
            "{path}"
        );
    }
    for (name, target, entry) in [
        ("global", None, Some("private-mcp-portal")),
        ("global", Some("wrong"), Some("private-mcp-portal")),
        ("global", Some("global"), None),
        ("global", Some("global"), Some("wrong")),
        ("different", Some("global"), Some("private-mcp-portal")),
    ] {
        let mut request = http.post(format!("{public}/test-support/front-door/registry/{name}"));
        if let Some(value) = target {
            request = request.header("x-kek-ledger-target", value);
        }
        if let Some(value) = entry {
            request = request.header("x-central-entry", value);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403);
        assert!(response.bytes().await.unwrap().is_empty());
    }
    let spoofed = [
        ("x-central-entry", "wrong".into()),
        ("x-kek-ledger-target", "other".into()),
        ("x-roster-caller-probe", "must-be-stripped".into()),
        ("authorization", "invalid".into()),
        ("cookie", "test=private".into()),
    ];
    assert_eq!(
        f.post_with(ROUTE, &exists(ORG), &spoofed).await,
        (
            200,
            json!({"result":"organizationExists","organizationId":ORG,"exists":false})
        )
    );
    assert_eq!(
        f.request_bytes(Method::GET, ROUTE, &Value::Null, &[]).await,
        (405, vec![])
    );
    assert_eq!(
        f.post_bytes(
            ROUTE,
            &json!("x".repeat(MAX_ORGANIZATION_ROSTER_BODY_BYTES)),
            &[]
        )
        .await,
        (413, vec![])
    );
    for bad in [
        page(Value::Null, 0),
        page(Value::Null, 26),
        page(json!("page-two"), 1),
        json!({"operation":"listOrganizationIdsPage","limit":1}),
        json!({"operation":"organizationExists","organizationId":ORG,"extra":true}),
    ] {
        assert_eq!(f.post_bytes(ROUTE, &bad, &[]).await, (400, vec![]));
    }
    f.close().await;
}

#[tokio::test]
async fn registry_outage_precedes_the_first_stamp_and_cold_replay_repairs_membership() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let f = Fixture::cold_persistent(directory.path(), &ticket_keks()).await;
    let initial = signed::stamp(ORG, NOW_SECONDS).unwrap();
    let invalid = signed::tamper_signature(&initial).unwrap();
    assert_eq!(
        f.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":invalid})
        )
        .await
        .0,
        422
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], false);
    assert!(control(&f, "set-unavailable", json!(true)).await.unwrap());
    assert_eq!(f.post_bytes(ROUTE, &exists(ORG), &[]).await, (503, vec![]));
    assert_eq!(
        f.post_bytes(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":initial}),
            &[]
        )
        .await,
        (503, vec![])
    );
    assert!(
        f.read("SELECT id FROM signin_organization_identity")
            .await
            .rows
            .is_empty()
    );
    assert!(control(&f, "set-unavailable", json!(false)).await.unwrap());
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], false);
    let retry = signed::stamp(ORG, NOW_SECONDS + 1).unwrap();
    assert_ne!(initial, retry);
    assert_eq!(
        f.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":retry})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        f.read("SELECT id FROM signin_organization_identity")
            .await
            .rows
            .len(),
        1
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], true);
    f.close().await;
    let f = Fixture::cold_persistent(directory.path(), &ticket_keks()).await;
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], true);
    assert!(
        control(
            &f,
            "delete-roster-organization",
            json!({"organizationId":ORG}),
        )
        .await
        .unwrap()
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], false);
    let response = client()
        .unwrap()
        .post(format!(
            "{}/test-support/ticket-custody/org/{ORG}/read-floor",
            f.host.public_origin()
        ))
        .json(&())
        .send()
        .await
        .unwrap();
    // Stage 3 restores the open-time OrgNotInRoster refusal after backfill.
    assert_eq!(response.status(), 200);
    let floor: Result<
        Option<collaboration_central_core::org_kek_fence::OrgFloorState>,
        collaboration_central_core::org_kek_fence::OrgKekFenceError,
    > = response.json().await.unwrap();
    assert!(floor.unwrap().is_some());
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], false);
    let audit = "SELECT * FROM signin_change_records ORDER BY id";
    let before = f.read(audit).await;
    assert_eq!(before.rows.len(), 1);
    assert_eq!(
        f.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":initial})
        )
        .await
        .0,
        200
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], true);
    assert_eq!(f.read(audit).await, before);
    assert_eq!(
        f.post(DIGEST, &json!({"organizationId":ORG})).await.1["digest"],
        signed::digest(&retry)
    );
    f.close().await;
}

async fn walk(f: &Fixture, expected: &[String], limit: u8) {
    let mut cursor = Value::Null;
    let mut remaining = expected;
    loop {
        let (status, answer) = f.post(ROUTE, &page(cursor.clone(), limit)).await;
        assert_eq!(status, 200);
        let (items, tail) = remaining.split_at(remaining.len().min(usize::from(limit)));
        let next = match (items.last(), tail.is_empty()) {
            (Some(last), false) => json!(format!("v1.{last}")),
            _ => Value::Null,
        };
        assert_eq!(
            answer,
            json!({"result":"organizationIdsPage","organizationIds":items,"nextCursor":next})
        );
        if tail.is_empty() {
            break;
        }
        assert_ne!(cursor, next);
        remaining = tail;
        cursor = next;
    }
}

#[test]
fn generated_limits_walk_real_private_roster_pages() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let f = runtime.block_on(Fixture::new());
    let mut expected = Vec::new();
    for count in [0usize, 1, 25, 26, 55] {
        runtime.block_on(async {
            while expected.len() < count {
                let raw = format!("019f0000-0000-7000-8000-{:012x}", 1000 - expected.len());
                let id = raw.clone().try_into().unwrap();
                f.host.central(&id).await;
                let stamp = signed::stamp(&raw, NOW_SECONDS).unwrap();
                assert_eq!(
                    f.post(
                        PROVISION,
                        &json!({"organizationId":raw,"organizationStatement":stamp})
                    )
                    .await
                    .0,
                    200
                );
                expected.push(raw);
            }
            expected.sort();
            walk(&f, &expected, 25).await;
        });
        hegel::Hegel::new(|tc| {
            let limit = tc.draw(
                hegel::generators::integers::<u8>()
                    .min_value(1)
                    .max_value(25),
            );
            runtime.block_on(walk(&f, &expected, limit));
        })
        .settings(hegel::Settings::new().test_cases(5))
        .run();
    }
    runtime.block_on(f.close());
}

#[tokio::test]
async fn expired_unrostered_stamp_requires_the_current_digest_before_backfill() {
    let f = Fixture::new().await;
    let stamp = signed::stamp(ORG, NOW_SECONDS).unwrap();
    assert_eq!(f.provision_statement(&stamp).await.0, 200);
    let org = json!({"organizationId":ORG});
    assert!(
        control(&f, "delete-roster-organization", org.clone())
            .await
            .unwrap()
    );
    f.clock
        .advance(std::time::Duration::from_secs(
            signed::LIFETIME_SECONDS.try_into().unwrap(),
        ))
        .unwrap();
    f.runtime().await;
    let now = NOW_SECONDS + signed::LIFETIME_SECONDS;
    let audit = "SELECT * FROM signin_change_records ORDER BY id";
    let before = f.read(audit).await;
    let setup = signed::stamp(ORG, now).unwrap();
    assert_eq!(
        f.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":setup})
        )
        .await
        .0,
        409
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], false);
    assert_eq!(f.read(audit).await, before);
    let (status, digest) = f.post(DIGEST, &org).await;
    assert_eq!(status, 200);
    assert_eq!(digest["digest"], signed::digest(&stamp));
    let replacement = signed::renewal(ORG, &stamp, now, 0).unwrap();
    assert_eq!(
        f.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":replacement})
        )
        .await
        .0,
        200
    );
    assert_eq!(f.post(ROUTE, &exists(ORG)).await.1["exists"], true);
    assert_eq!(
        f.post(DIGEST, &org).await.1["digest"],
        signed::digest(&replacement)
    );
    assert_eq!(f.read(audit).await.rows.len(), 2);
    f.close().await;
}
