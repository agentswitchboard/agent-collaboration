//! Central's three WebSocket routes as one table: how each carries its
//! bearer, which `Origin` it admits, which calls it answers, and that one
//! bearer opens one socket.

use super::super::{ALLOWED_WEB_ORIGIN, NOW_SECONDS, Person, fresh_request_id};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors, owning_rows};
use super::{client_claims, correlation, create_workspace, dial, machine_revocation, read};
use crate::ConformanceResult as Result;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};
use std::time::Duration;

/// The only subprotocol a person route's 101 may name.
pub const LINK_SUBPROTOCOL: &str = "switchboard.v1";

/// Every bearer this organization has recorded as used, as `[jti, expires_at]`.
const USED_BEARERS: &str = "SELECT json_array(jti, expires_at) FROM login_used_client_link_jtis \
    ORDER BY jti";

/// One of central's WebSocket routes, read from a URL's path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkRoute {
    Web,
    Cli,
    Machine,
}

impl LinkRoute {
    pub fn of(url: &str) -> Result<Self> {
        let path = url.split(['?', '#']).next().unwrap_or(url);
        if path.ends_with("/ws/web") {
            Ok(Self::Web)
        } else if path.ends_with("/ws/cli") {
            Ok(Self::Cli)
        } else if path.ends_with("/link") {
            Ok(Self::Machine)
        } else {
            Err("not a central WebSocket route".into())
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Web => "/ws/web",
            Self::Cli => "/ws/cli",
            Self::Machine => "/link",
        }
    }

    /// The same organization's URL for this route, from any of its route URLs.
    pub fn sibling(self, url: &str) -> Result<String> {
        let route = Self::of(url)?;
        let base = url
            .strip_suffix(route.suffix())
            .ok_or("route URL carries a query")?;
        Ok(format!("{base}{}", self.suffix()))
    }
}

/// A person bearer minted for `route` (web or CLI): its audience and profile.
pub fn client_link_bearer(
    person: &Person,
    route: LinkRoute,
    now: i64,
    snapshot: i64,
    session: i64,
) -> Result<String> {
    super::sign_bearer(&client_claims(person, route, now, snapshot, session)?)
}

/// A raw handshake on `url` with the bearer carried as that route requires.
pub fn upgrade_request(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<reqwest::RequestBuilder> {
    Ok(with_carriage(
        handshake(client.get(url)),
        LinkRoute::of(url)?,
        token,
    ))
}

pub(super) fn with_carriage(
    request: reqwest::RequestBuilder,
    route: LinkRoute,
    token: &str,
) -> reqwest::RequestBuilder {
    match route {
        LinkRoute::Machine => request.bearer_auth(token),
        LinkRoute::Web => request
            .header("origin", ALLOWED_WEB_ORIGIN)
            .header("sec-websocket-protocol", carried(token)),
        LinkRoute::Cli => request.header("sec-websocket-protocol", carried(token)),
    }
}

/// One upgrade expected to be refused: its status and body.
pub async fn refused_upgrade(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<(u16, Vec<u8>)> {
    let response = upgrade_request(client, url, token)?.send().await?;
    Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
}

pub(super) fn handshake(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
}

pub(super) fn carried(token: &str) -> String {
    format!("{LINK_SUBPROTOCOL}, bearer.{token}")
}

/// A bearer opens one socket. A second upgrade with it is refused with an
/// empty 401 and no effect; a 503 while central has no standing records
/// nothing, so the same bearer is admitted once standing returns; and a
/// record is pruned once its bearer has expired on the injected clock.
pub async fn check_person_link_replay(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let organization = host.organization();
    let web = host.person_url(organization);
    let cli = LinkRoute::Cli.sibling(&web)?;
    let client = host.public_client();
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let minted = |route, now| -> Result<(String, String)> {
        let claims = client_claims(&owner, route, now, 100, 140)?;
        let jti = claims
            .get("jti")
            .and_then(Value::as_str)
            .ok_or("bearer jti")?
            .to_owned();
        Ok((super::sign_bearer(&claims)?, jti))
    };
    let (first, first_jti) = minted(LinkRoute::Web, NOW_SECONDS)?;

    // Stamped, but no organization floor: central cannot judge anyone yet.
    host.stamp_organization().await?;
    let (status, body) = refused_upgrade(client, &web, &first).await?;
    if status != 503 || !body.is_empty() {
        return Err(
            format!("an upgrade without standing expected an empty 503, got {status}").into(),
        );
    }
    if !host.rows(USED_BEARERS).await?.is_empty() {
        return Err("a 503 recorded the bearer as used".into());
    }
    install_owner_floors(host).await?;
    let mut socket = dial(client, &web, &first).await?;
    expect_answer(&mut socket, organization).await?;

    for (label, url) in [("the same route", &web), ("the other route", &cli)] {
        let before = owning_rows(host).await?;
        let used = host.rows(USED_BEARERS).await?;
        let (status, body) = refused_upgrade(client, url, &first).await?;
        if status != 401 || !body.is_empty() {
            return Err(format!("a replay on {label} expected an empty 401, got {status}").into());
        }
        if owning_rows(host).await? != before || host.rows(USED_BEARERS).await? != used {
            return Err(format!("a replay on {label} had an effect").into());
        }
    }
    if host.rows(USED_BEARERS).await? != vec![json!([first_jti, (NOW_SECONDS + 59) * 1000])] {
        return Err("the admitted bearer was not recorded until its own expiry".into());
    }
    // The first socket is still open and answering.
    expect_answer(&mut socket, organization).await?;

    // One millisecond before the first bearer expires its record stays.
    host.advance(Duration::from_millis(58_999)).await?;
    let (second, second_jti) = minted(LinkRoute::Cli, NOW_SECONDS + 58)?;
    let mut cli_socket = dial(client, &cli, &second).await?;
    expect_answer(&mut cli_socket, organization).await?;
    let no_floor = client_link_bearer(
        &Person::member(organization, NOW_SECONDS + 58)?,
        LinkRoute::Cli,
        NOW_SECONDS + 58,
        100,
        140,
    )?;
    for (label, token) in [
        ("CLI bearer replay", &second),
        ("CLI person without a floor", &no_floor),
    ] {
        let before = owning_rows(host).await?;
        let used = host.rows(USED_BEARERS).await?;
        let (status, body) = refused_upgrade(client, &cli, token).await?;
        if status != 401 || !body.is_empty() {
            return Err(format!("{label}: expected empty 401, got {status}").into());
        }
        if owning_rows(host).await? != before || host.rows(USED_BEARERS).await? != used {
            return Err(format!("{label} changed owning rows or spent a token").into());
        }
    }
    expect_answer(&mut cli_socket, organization).await?;
    let mut expected = [first_jti.clone(), second_jti.clone()];
    expected.sort();
    if host
        .rows(USED_BEARERS)
        .await?
        .iter()
        .map(|row| row[0].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>()
        != expected
    {
        return Err("a record was pruned before its bearer expired".into());
    }
    // At the first bearer's expiry the next admission prunes it.
    host.advance(Duration::from_millis(1)).await?;
    let (third, third_jti) = minted(LinkRoute::Web, NOW_SECONDS + 59)?;
    dial(client, &web, &third).await?;
    let mut expected = [second_jti, third_jti];
    expected.sort();
    let remaining: Vec<_> = host
        .rows(USED_BEARERS)
        .await?
        .iter()
        .map(|row| row[0].as_str().unwrap_or_default().to_owned())
        .collect();
    if remaining != expected {
        return Err("the expired bearer's record was not pruned".into());
    }
    Ok(())
}

/// A lookup of an absent workspace on an admitted socket.
async fn expect_answer(socket: &mut WebSocket, organization: &str) -> Result<()> {
    let serial = 0x0e00;
    let kind = call_result(
        socket,
        serial,
        organization,
        "lookupOrganizationWorkspace",
        json!({"workspaceId":fresh_request_id(NOW_SECONDS)?}),
    )
    .await?;
    if kind != "answered" {
        return Err(format!("an admitted socket's lookup was {kind}").into());
    }
    Ok(())
}

/// Approvals/D1, D5: both person routes answer the five organization calls
/// and pass each of the three approval calls to the organization, on every
/// frame. No approval call is refused `notPermitted` by the client-type policy.
pub async fn check_client_route_allowlist(host: &impl PersonLinkEdgeHost) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let web = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let client = host.public_client();
    let mut serial = 0x0d00;
    for route in [LinkRoute::Web, LinkRoute::Cli] {
        let url = route.sibling(&web)?;
        let mut socket = dial(
            client,
            &url,
            &client_link_bearer(&owner, route, NOW_SECONDS, 100, 140)?,
        )
        .await?;
        let approvals = [
            ("listPersonApprovals", json!({"filter":"waiting"})),
            (
                "readPersonApproval",
                json!({"requestId":fresh_request_id(NOW_SECONDS)?}),
            ),
            (
                "decidePersonApproval",
                json!({"requestId":fresh_request_id(NOW_SECONDS)?,
                    "operationId":fresh_request_id(NOW_SECONDS)?,
                    "answer":{"kind":"approval","optionId":1}}),
            ),
        ];
        let organization_calls = [
            (
                "lookupOrganizationWorkspace",
                json!({"workspaceId":fresh_request_id(NOW_SECONDS)?}),
            ),
            (
                "listOrganizationWorkspaces",
                json!({"operationId":fresh_request_id(NOW_SECONDS)?,"limit":1}),
            ),
            ("readOrganizationChangeRecords", json!({"limit":1})),
        ];
        for (call, body) in approvals
            .iter()
            .chain(organization_calls.iter())
            .chain(approvals.iter())
        {
            serial += 1;
            let kind = call_result(&mut socket, serial, organization, call, body.clone()).await?;
            let reached = if *call == "listPersonApprovals" || !call.contains("Approval") {
                kind == "answered"
            } else {
                // A read or decision of an unknown request reaches the
                // organization and is answered or refused there, never by policy.
                kind != "refused:notPermitted" && !kind.starts_with("unrecognized")
            };
            if !reached {
                return Err(format!("{route:?}: {call} was {kind}").into());
            }
        }
        serial += 1;
        create_workspace::create(
            &mut socket,
            organization,
            &fresh_request_id(NOW_SECONDS)?,
            &format!("Created on the {route:?} route"),
            serial,
        )
        .await?;
        serial += 1;
        machine_revocation::revoke(
            &mut socket,
            organization,
            &fresh_request_id(NOW_SECONDS)?,
            "019f0000-0000-7000-8000-00000000c9fe",
            serial,
        )
        .await?;
    }
    Ok(())
}

/// Sends one typed call and returns `answered` or `refused:<reason>`.
async fn call_result(
    socket: &mut WebSocket,
    serial: u16,
    organization: &str,
    call: &str,
    body: Value,
) -> Result<String> {
    let correlation_id = correlation(serial)?;
    let frame = json!({"kind":"callCentral","correlationId":correlation_id,"request":{
        "call":call,"envelope":{"target":organization,"body":body}}});
    socket.send(Message::Text(frame.to_string())).await?;
    let Message::Text(reply) = read(socket, "typed call reply").await? else {
        return Err(format!("{call}: expected a text reply").into());
    };
    let reply: Value = serde_json::from_str(&reply)?;
    if reply.get("kind") != Some(&json!("centralCallReply"))
        || reply.get("correlationId") != Some(&json!(correlation_id))
    {
        return Err(format!("{call}: expected its correlated reply").into());
    }
    Ok(
        match reply.pointer("/result/kind").and_then(Value::as_str) {
            Some("answered") => "answered".to_owned(),
            Some("refused") => format!(
                "refused:{}",
                reply
                    .pointer("/result/reason/kind")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
            ),
            _ => format!("unrecognized {reply}"),
        },
    )
}
