//! M3: an organization's object serves a link route only from the front door
//! and a sign-in route only from the private entry, each marked with its
//! `x-central-entry`; the private entry judges path and method before it
//! reads any body.
use super::support::{Fixture, ORG, PROVISION};
use central_link_protocol::PersonLinkCloseCode;
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use collaboration_central_conformance::signin_fixtures::{
    self as fixture, IssuerReply, NOW_SECONDS, Person, machine_token,
    person_link::{LinkRoute, client_link_bearer, dial, read, upgrade_request},
};
use futures_util::SinkExt;
use reqwest_websocket::Message;
use std::time::Duration;

const COLD_ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000c6b1";

async fn signin_table(fixture: &Fixture) -> Vec<Vec<SqlValue>> {
    let organization = COLD_ORGANIZATION.to_owned().try_into().unwrap();
    let schema: Result<ReadOutcome, StoreFailure> = fixture.host.cold_runtime(&organization)
        .control("raw-read", &Statement {
            sql: "SELECT name FROM sqlite_schema WHERE type='table' AND name='signin_organization_identity'",
            args: vec![],
        })
        .await
        .unwrap();
    schema.unwrap().rows
}

async fn object_calls(client: &reqwest::Client, origin: &str, organization: &str) -> u64 {
    client
        .get(format!(
            "{origin}/test-support/front-door/object-calls/{organization}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// A body over the entries' 2 MiB bound.
fn oversized() -> Vec<u8> {
    vec![b' '; 3 * 1024 * 1024]
}

/// Requests built outside both entries carry no `x-central-entry`; the object
/// refuses each link route with an empty 403 and each sign-in route with 404,
/// even with a well-formed upgrade and a valid bearer.
#[tokio::test]
async fn an_object_refuses_requests_no_entry_built() {
    let f = Fixture::new().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let owner = Person::owner(COLD_ORGANIZATION, NOW_SECONDS).unwrap();
    let origin = f.host.public_origin().to_owned();
    for (route, token) in [
        (
            "ws/web",
            client_link_bearer(&owner, LinkRoute::Web, NOW_SECONDS, 100, 140).unwrap(),
        ),
        (
            "ws/cli",
            client_link_bearer(&owner, LinkRoute::Cli, NOW_SECONDS, 100, 140).unwrap(),
        ),
        (
            "link",
            machine_token(
                COLD_ORGANIZATION,
                "019f0000-0000-7000-8000-00000000d2a1",
                "019f0000-0000-7000-8000-00000000d2a2",
                NOW_SECONDS,
                NOW_SECONDS + 300,
            )
            .unwrap(),
        ),
    ] {
        // `upgrade_request` takes its carriage from the route at the URL's end.
        let url = format!(
            "{origin}/test-support/front-door/unmarked/{COLD_ORGANIZATION}/v1/organizations/{COLD_ORGANIZATION}/{route}"
        );
        let response = upgrade_request(&client, &url, &token)
            .unwrap()
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        assert_eq!(status, 403, "{route}");
        assert!(response.bytes().await.unwrap().is_empty(), "{route}");
        assert!(
            signin_table(&f).await.is_empty(),
            "{route} created the org schema"
        );
    }
    let body = serde_json::json!({"organizationId":COLD_ORGANIZATION,
        "organizationStatement":fixture::stamp(COLD_ORGANIZATION, NOW_SECONDS).unwrap()});
    let provision = client
        .post(format!(
            "{origin}/test-support/front-door/unmarked/{COLD_ORGANIZATION}{PROVISION}"
        ))
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(provision.status().as_u16(), 404);
    assert!(
        signin_table(&f).await.is_empty(),
        "unmarked provision created the org schema"
    );
    // The same statement through the private entry is accepted.
    let organization = COLD_ORGANIZATION.to_owned().try_into().unwrap();
    f.host.central(&organization).await;
    let (status, _) = f.post(PROVISION, &body).await;
    assert_eq!(status, 200);
    assert_eq!(
        signin_table(&f).await,
        [vec![SqlValue::Text("signin_organization_identity".into())]]
    );
    f.close().await;
}

#[tokio::test]
async fn public_worker_ignores_caller_supplied_entry_markers() {
    let f = Fixture::new().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let origin = f.host.public_origin();
    let body = serde_json::json!({"organizationId":COLD_ORGANIZATION,
        "organizationStatement":fixture::stamp(COLD_ORGANIZATION, NOW_SECONDS).unwrap()});
    let response = client
        .post(format!("{origin}{PROVISION}"))
        .header("x-central-entry", "private-signin")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 404);
    drop(response);
    assert_eq!(object_calls(&client, origin, COLD_ORGANIZATION).await, 0);

    let url = format!("{origin}/v1/organizations/{ORG}/ws/cli");
    let before = object_calls(&client, origin, ORG).await;
    let response = upgrade_request(&client, &url, "invalid.fixture.token")
        .unwrap()
        .header("x-central-entry", "private-signin")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 401);
    assert_eq!(object_calls(&client, origin, ORG).await, before);

    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    let owner = Person::owner(ORG, NOW_SECONDS).unwrap();
    let token = client_link_bearer(&owner, LinkRoute::Cli, NOW_SECONDS, 100, 140).unwrap();
    let response = upgrade_request(&client, &url, &token)
        .unwrap()
        .header("x-central-entry", "private-signin")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 101);
    assert_eq!(
        response.headers()["sec-websocket-protocol"],
        "switchboard.v1"
    );
    drop(response);
    f.close().await;
}

#[tokio::test]
async fn person_only_object_auto_pongs_without_dispatching_the_heartbeat() {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let owner = Person::owner(ORG, NOW_SECONDS).unwrap();
    let url = format!("{}/v1/organizations/{ORG}/ws/cli", f.host.public_origin());
    let token = client_link_bearer(&owner, LinkRoute::Cli, NOW_SECONDS, 30, 60).unwrap();
    let mut socket = dial(&client, &url, &token).await.unwrap();

    // An application-dispatched frame now closes the connection. A literal
    // heartbeat still gets the platform reply, even with zero machine sockets.
    f.clock.advance(Duration::from_secs(30)).unwrap();
    f.runtime().await;
    socket.send(Message::Text("ping".into())).await.unwrap();
    assert!(
        matches!(read(&mut socket, "platform heartbeat").await.unwrap(), Message::Text(text) if text == "pong")
    );
    let lookup = serde_json::json!({
        "kind":"callCentral", "correlationId":"019f0000-0000-7000-8000-00000000c6b2",
        "request":{"call":"lookupOrganizationWorkspace", "envelope":{"target":ORG,
            "body":{"workspaceId":"019f0000-0000-7000-8000-00000000c6b3"}}},
    });
    socket
        .send(Message::Text(lookup.to_string()))
        .await
        .unwrap();
    assert!(
        matches!(read(&mut socket, "expired typed call").await.unwrap(), Message::Close { code, .. } if u16::from(code) == PersonLinkCloseCode::Reconnect.code())
    );
    f.close().await;
}

#[tokio::test]
async fn bearer_expired_while_the_front_door_waited_for_keys_is_not_forwarded() {
    let f = Fixture::new().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let origin = f.host.public_origin();
    let url = format!("{origin}/v1/organizations/{ORG}/ws/cli");
    let owner = Person::owner(ORG, NOW_SECONDS).unwrap();
    let token = client_link_bearer(&owner, LinkRoute::Cli, NOW_SECONDS, 100, 140).unwrap();
    let mut held = f.keys.hold_next_fetch();
    let mut request = std::pin::pin!(upgrade_request(&client, &url, &token).unwrap().send());
    tokio::select! {
        requested = held.until_requested() => requested.unwrap(),
        early = &mut request => panic!("upgrade settled before the held key fetch: {early:?}"),
    }
    f.clock.advance(Duration::from_secs(60)).unwrap();
    f.runtime().await;
    let before = object_calls(&client, origin, ORG).await;
    held.send_issuer_reply(IssuerReply::Document(fixture::published_keys().unwrap()))
        .unwrap();
    let response = request.await.unwrap();
    assert_eq!(response.status().as_u16(), 401);
    assert!(response.bytes().await.unwrap().is_empty());
    assert_eq!(object_calls(&client, origin, ORG).await, before);
    f.close().await;
}

#[tokio::test]
async fn workerd_refuses_a_key_document_over_64_kib_before_forwarding() {
    let f = Fixture::new().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let origin = f.host.public_origin();
    let url = format!("{origin}/v1/organizations/{ORG}/ws/cli");
    let owner = Person::owner(ORG, NOW_SECONDS).unwrap();
    let token = client_link_bearer(&owner, LinkRoute::Cli, NOW_SECONDS, 100, 140).unwrap();
    let mut held = f.keys.hold_next_fetch();
    let before = object_calls(&client, origin, ORG).await;
    let mut request = std::pin::pin!(upgrade_request(&client, &url, &token).unwrap().send());
    tokio::select! {
        requested = held.until_requested() => requested.unwrap(),
        early = &mut request => panic!("upgrade settled before the held key fetch: {early:?}"),
    }
    let mut keys = fixture::published_keys().unwrap();
    keys["padding"] = serde_json::json!("a".repeat(64 * 1024));
    held.send_issuer_reply(IssuerReply::Document(keys)).unwrap();
    let response = request.await.unwrap();
    assert_eq!(response.status().as_u16(), 503);
    assert!(response.bytes().await.unwrap().is_empty());
    assert_eq!(object_calls(&client, origin, ORG).await, before);
    f.close().await;
}

/// An unknown path and a non-POST method are refused before the body is read,
/// so neither answers 413 for an oversized upload; a sign-in POST still reads
/// its body and refuses one over the bound.
#[tokio::test]
async fn the_private_entry_judges_path_and_method_before_reading_a_body() {
    let f = Fixture::new().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let private = f.host.signin_origin();
    for (method, path, expected) in [
        (reqwest::Method::POST, "/internal/unknown-route", 404),
        (reqwest::Method::PUT, PROVISION, 405),
        (reqwest::Method::POST, PROVISION, 413),
    ] {
        let response = client
            .request(method.clone(), format!("{private}{path}"))
            .header("content-type", "application/json")
            .body(oversized())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected, "{method} {path}");
    }
    f.close().await;
}
