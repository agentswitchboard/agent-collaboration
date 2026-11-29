//! Person-link upgrades refused by the live floors, the organization's stamp,
//! and the exact millisecond edges of the bearer's three deadlines.
//!
//! These carry the oracles of the signed admin routes' admission and deadline
//! cases onto the person link: the same refusal, and an owning store unchanged
//! by it.

use super::super::{MEMBER_SUBJECT, NOW_SECONDS, POLICY, Person, fresh_request_id};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors, owning_rows};
use super::organization_reads::{answered, expect_call};
use super::{claims, dial, expect_pong, expect_reconnect, organization_revision, sign_bearer};
use crate::ConformanceResult as Result;
use reqwest_websocket::WebSocket;
use serde_json::json;
use std::time::Duration;

const REVISIONS: &str = "/internal/organization-authorization-revisions";
const LOOKUP_CALL: &str = "lookupOrganizationWorkspace";
/// The deadline under test lies this far after the scenario's start.
const BOUND_MILLIS: u64 = 30_000;

/// One reason the live organization refuses a well-signed person-link bearer.
#[derive(Clone, Copy, Debug)]
pub enum AdmissionRefusalCase {
    /// The person floor names another authorization subject than the bearer.
    WrongSubject,
    /// The bearer's permission policy digest is not the organization floor's.
    PolicyDigestMismatch,
    /// The organization floor's current revision is `stopped`.
    StoppedOrganization,
    /// The organization floor's current revision is `deleted`.
    DeletedOrganization,
    /// The organization has no stamp, so it can hold no floor.
    UnstampedOrganization,
    /// The organization is stamped but central holds no organization floor.
    StampedWithoutOrganizationFloor,
}

impl AdmissionRefusalCase {
    /// A person central can judge is refused 401. An organization central has
    /// no standing for yet answers 503, the status sign-in's guard recovers on.
    const fn expected_status(self) -> u16 {
        match self {
            Self::UnstampedOrganization | Self::StampedWithoutOrganizationFloor => 503,
            Self::WrongSubject
            | Self::PolicyDigestMismatch
            | Self::StoppedOrganization
            | Self::DeletedOrganization => 401,
        }
    }
}

/// Each case's bearer gets its empty refusal status and changes no owning
/// row; the same bearer with only that one fact corrected is admitted first.
pub async fn check_person_link_admission_refusal(
    host: &impl PersonLinkEdgeHost,
    case: AdmissionRefusalCase,
) -> Result<()> {
    let organization = host.organization();
    let url = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let mut refused = Person::owner(organization, NOW_SECONDS)?;
    match case {
        AdmissionRefusalCase::UnstampedOrganization => {
            let (status, _) = host
                .post(REVISIONS, &organization_revision(organization, 3))
                .await?;
            if status != 503 {
                return Err(format!("an unstamped organization accepted a floor: {status}").into());
            }
        }
        AdmissionRefusalCase::StampedWithoutOrganizationFloor => {
            // A valid stamp alone does not give central standing to judge a person.
            host.stamp_organization().await?;
        }
        AdmissionRefusalCase::WrongSubject => {
            admitted_control(host, &owner).await?;
            refused.subject = MEMBER_SUBJECT.to_owned();
        }
        AdmissionRefusalCase::PolicyDigestMismatch => {
            admitted_control(host, &owner).await?;
            refused.policy_digest = "0".repeat(POLICY.len());
        }
        AdmissionRefusalCase::StoppedOrganization | AdmissionRefusalCase::DeletedOrganization => {
            admitted_control(host, &owner).await?;
            let state = if matches!(case, AdmissionRefusalCase::StoppedOrganization) {
                "stopped"
            } else {
                "deleted"
            };
            let mut revision = organization_revision(organization, 4);
            *revision
                .get_mut("state")
                .ok_or("organization floor state")? = json!(state);
            let (status, _) = host.post(REVISIONS, &revision).await?;
            if status != 200 {
                return Err(format!("{state} organization revision: HTTP {status}").into());
            }
            refused.organization_revision = 4;
        }
    }
    let before = owning_rows(host).await?;
    let token = sign_bearer(&claims(&refused, NOW_SECONDS, 100, 140)?)?;
    let (status, body) = upgrade(host.public_client(), &url, &token).await?;
    let expected = case.expected_status();
    if status != expected || !body.is_empty() {
        return Err(
            format!("{case:?}: expected an empty HTTP {expected}, got {status} {body:?}").into(),
        );
    }
    if owning_rows(host).await? != before {
        return Err(format!("{case:?}: the refused upgrade changed owning rows").into());
    }
    Ok(())
}

/// Stamps the organization, installs the owner's floors and admits the owner.
async fn admitted_control(host: &impl PersonLinkEdgeHost, owner: &Person) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let token = sign_bearer(&claims(owner, NOW_SECONDS, 100, 140)?)?;
    let mut socket = dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &token,
    )
    .await?;
    expect_pong(&mut socket).await
}

/// The one deadline of a person-link bearer that falls first.
#[derive(Clone, Copy, Debug)]
pub enum PersonLinkDeadline {
    /// The bearer's `exp`, which bounds only the upgrade.
    Token,
    /// `session_expires_at_ms`, which bounds the upgrade and the open socket.
    Session,
    /// `authorization_snapshot_valid_until_ms`, which bounds both as well.
    Snapshot,
}

/// One millisecond before the deadline an upgrade is admitted and open
/// sockets answer calls; at the deadline an upgrade is refused with an empty
/// HTTP 401 that changes no owning row, and an open socket is told to
/// reconnect on its next call unless the deadline is the token's own.
pub async fn check_person_link_deadline_edge(
    host: &impl PersonLinkEdgeHost,
    deadline: PersonLinkDeadline,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let url = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let bearer = || -> Result<String> {
        // The others fall later; `exp` stays within the upgrade's 60 second life.
        let mut bound = match deadline {
            PersonLinkDeadline::Token => claims(&owner, NOW_SECONDS, 90, 60)?,
            PersonLinkDeadline::Session => claims(&owner, NOW_SECONDS, 60, 30)?,
            PersonLinkDeadline::Snapshot => claims(&owner, NOW_SECONDS, 30, 60)?,
        };
        if matches!(deadline, PersonLinkDeadline::Token) {
            *bound.get_mut("exp").ok_or("bearer expiry")? = json!(NOW_SECONDS + 30);
        }
        sign_bearer(&bound)
    };
    let (before_bound, at_bound) = (bearer()?, bearer()?);
    let mut opened_at_start = dial(host.public_client(), &url, &bearer()?).await?;

    host.advance(Duration::from_millis(BOUND_MILLIS - 1))
        .await?;
    let mut opened_before_bound = dial(host.public_client(), &url, &before_bound).await?;
    for (serial, socket) in [(1, &mut opened_at_start), (2, &mut opened_before_bound)] {
        expect_current(socket, organization, serial).await?;
    }

    host.advance(Duration::from_millis(1)).await?;
    let before = owning_rows(host).await?;
    let (status, body) = upgrade(host.public_client(), &url, &at_bound).await?;
    if status != 401 || !body.is_empty() {
        return Err(format!(
            "{deadline:?}: an upgrade at the deadline expected an empty HTTP 401, got {status}"
        )
        .into());
    }
    if owning_rows(host).await? != before {
        return Err(format!("{deadline:?}: the refused upgrade changed owning rows").into());
    }
    for (serial, socket) in [(3, &mut opened_at_start), (4, &mut opened_before_bound)] {
        if matches!(deadline, PersonLinkDeadline::Token) {
            expect_current(socket, organization, serial).await?;
        } else {
            send_lookup(socket, organization, serial).await?;
            expect_reconnect(socket, "a call at the deadline").await?;
        }
    }
    Ok(())
}

/// A lookup of an absent workspace is answered: the socket is still current.
async fn expect_current(socket: &mut WebSocket, organization: &str, serial: u16) -> Result<()> {
    let absent = fresh_request_id(NOW_SECONDS)?;
    expect_call(
        socket,
        serial,
        organization,
        LOOKUP_CALL,
        json!({"workspaceId":absent}),
        answered(organization, LOOKUP_CALL, json!({"result":"absent"})),
    )
    .await
}

async fn send_lookup(socket: &mut WebSocket, organization: &str, serial: u16) -> Result<()> {
    use futures_util::SinkExt;
    let frame = json!({"kind":"callCentral","correlationId":super::correlation(serial)?,"request":{
        "call":LOOKUP_CALL,"envelope":{"target":organization,"body":{"workspaceId":fresh_request_id(NOW_SECONDS)?}}
    }});
    socket
        .send(reqwest_websocket::Message::Text(frame.to_string()))
        .await?;
    Ok(())
}

/// One upgrade request that is expected to be refused; returns its status and body.
async fn upgrade(client: &reqwest::Client, url: &str, token: &str) -> Result<(u16, Vec<u8>)> {
    let response = client
        .get(url)
        .bearer_auth(token)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await?;
    Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
}
