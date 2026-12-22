//! Probe removed signed person routes through the actual private entry on both hosts.
//! Approvals and the organization workspace, audit and revocation operations
//! moved to typed person-link calls; their old paths answer as unknown routes.

use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

use super::{NOW_SECONDS, ORGANIZATION, Person};
use crate::ConformanceResult;

/// The remaining private read that proves the entry still serves its organization.
const STATEMENT_DIGEST: &str = "/internal/organization-statement-digest";

#[cfg(feature = "session-link-test-support")]
/// A retired or never-served WebSocket route answers 404, however the
/// bearer is carried: `/person-link` anywhere, and every person route on the
/// private sign-in entry, which serves no WebSocket.
pub async fn check_websocket_route_absent(client: &Client, url: &str) -> ConformanceResult<()> {
    let person = Person::owner(ORGANIZATION, NOW_SECONDS)?;
    let bearer = super::person_link::person_link_bearer(&person, NOW_SECONDS, 100, 140)?;
    let response = client
        .get(url)
        .bearer_auth(&bearer)
        .header("origin", super::ALLOWED_WEB_ORIGIN)
        .header(
            "sec-websocket-protocol",
            format!("switchboard.v1, bearer.{bearer}"),
        )
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await?;
    if response.status() != StatusCode::NOT_FOUND {
        return Err(format!("{url}: expected 404, got {}", response.status()).into());
    }
    Ok(())
}

/// Central no longer verifies DPoP. These probes pair a signed access token
/// with a synthetic DPoP header and check only that each route is absent.
pub async fn check_removed_private_routes(
    client: &Client,
    origin: &str,
    expected_entry: Option<&str>,
) -> ConformanceResult<()> {
    let person = Person::owner(ORGANIZATION, NOW_SECONDS)?;
    let request = "019f0000-0000-7000-8000-00000000000a";
    let operation = "019f0000-0000-7000-8000-000000000064";
    let answer = json!({"kind":"approval","optionId":1});
    let workspace = "019f0000-0000-7000-8000-000000000065";
    let enrollment = "019f0000-0000-7000-8000-000000000066";
    let paths = [
        (
            "/organization-admin/v1/approval-list",
            json!({"organization":ORGANIZATION,"filter":"waiting"}),
        ),
        (
            "/organization-admin/v1/approval-read",
            json!({"organization":ORGANIZATION,"requestId":request}),
        ),
        (
            "/organization-admin/v1/approval-decide",
            json!({"organization":ORGANIZATION,"requestId":request,"operationId":operation,"answer":answer}),
        ),
        (
            "/organization-admin/v1/create-workspace",
            json!({"organizationId":ORGANIZATION,"operationId":operation,"name":"Removed route","description":""}),
        ),
        (
            "/organization-admin/v1/workspace-lookup",
            json!({"organizationId":ORGANIZATION,"workspaceId":workspace}),
        ),
        (
            "/organization-admin/v1/list-workspaces",
            json!({"organizationId":ORGANIZATION,"limit":100}),
        ),
        (
            "/organization-admin/v1/change-records",
            json!({"organizationId":ORGANIZATION,"limit":100}),
        ),
        (
            "/organization-admin/v1/revoke-machine-enrollment",
            json!({"organizationId":ORGANIZATION,"enrollmentId":enrollment}),
        ),
    ];

    let control = "/organization-admin/v1/unknown-route";
    let response = client
        .post(format!("{origin}{control}"))
        .json(&json!({}))
        .send()
        .await?;
    assert_eq!(entry(&response)?, expected_entry);
    let unknown = (response.status(), response.bytes().await?);
    assert_eq!(unknown.0, StatusCode::NOT_FOUND);
    assert!(unknown.1.is_empty());

    for (path, body) in paths {
        for (label, body) in [("missing address", json!({})), ("valid address", body)] {
            let response = signed_post(client, origin, &person, path, &body).await?;
            assert_eq!(entry(&response)?, expected_entry, "{path} {label}");
            assert_eq!(
                (response.status(), response.bytes().await?),
                unknown,
                "{path} {label}"
            );
        }
    }

    let response = client
        .post(format!("{origin}{STATEMENT_DIGEST}"))
        .json(&json!({"organizationId":ORGANIZATION}))
        .send()
        .await?;
    assert_eq!(entry(&response)?, expected_entry);
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&response.bytes().await?)?;
    assert!(
        body.get("digest")
            .and_then(Value::as_str)
            .is_some_and(|digest| digest.len() == 128),
        "remaining private operation: {body}"
    );
    Ok(())
}

async fn signed_post(
    client: &Client,
    origin: &str,
    person: &Person,
    path: &str,
    body: &Value,
) -> ConformanceResult<reqwest::Response> {
    let token = person.token(NOW_SECONDS, &|_| {})?;
    Ok(client
        .post(format!("{origin}{path}"))
        .header("authorization", format!("DPoP {token}"))
        .header("dpop", "synthetic.dpop.proof")
        .json(body)
        .send()
        .await?)
}

fn entry(response: &reqwest::Response) -> ConformanceResult<Option<&str>> {
    Ok(response
        .headers()
        .get("x-collaboration-central-entry")
        .map(reqwest::header::HeaderValue::to_str)
        .transpose()?)
}
