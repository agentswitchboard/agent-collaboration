//! M3: an organization's object serves a link route only from the front door
//! and a sign-in route only from the private entry, each marked with its
//! `x-central-entry`; the private entry judges path and method before it
//! reads any body.
use super::support::{Fixture, ORG, PROVISION};
use collaboration_central_conformance::signin_fixtures::{
    self as fixture, NOW_SECONDS, Person, machine_token,
    person_link::{LinkRoute, client_link_bearer, upgrade_request},
};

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
    let owner = Person::owner(ORG, NOW_SECONDS).unwrap();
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
                ORG,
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
            "{origin}/test-support/front-door/unmarked/{ORG}/v1/organizations/{ORG}/{route}"
        );
        let response = upgrade_request(&client, &url, &token)
            .unwrap()
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        assert_eq!(status, 403, "{route}");
        assert!(response.bytes().await.unwrap().is_empty(), "{route}");
    }
    let provision = client
        .post(format!(
            "{origin}/test-support/front-door/unmarked/{ORG}{PROVISION}"
        ))
        .header("content-type", "application/json")
        .body(
            serde_json::to_vec(&serde_json::json!({"organizationId":ORG,
                "organizationStatement":fixture::stamp(ORG, NOW_SECONDS).unwrap()}))
            .unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(provision.status().as_u16(), 404);
    // The same statement through the private entry is accepted.
    let (status, _) = f
        .post(
            PROVISION,
            &serde_json::json!({"organizationId":ORG,
                "organizationStatement":fixture::stamp(ORG, NOW_SECONDS).unwrap()}),
        )
        .await;
    assert_eq!(status, 200);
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
