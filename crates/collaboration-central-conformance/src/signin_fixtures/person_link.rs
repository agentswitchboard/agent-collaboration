//! The production person upgrade and lifecycle on either Central host.
//!
//! A person dials `/ws/web` (with the web app's `Origin`) or `/ws/cli` (with
//! none), carrying the bearer as `Sec-WebSocket-Protocol: switchboard.v1,
//! bearer.<jwt>`. The machine `/link` keeps `Authorization: Bearer`.

pub mod organization_reads;

mod admission_edges;
pub use admission_edges::{
    AdmissionRefusalCase, PersonLinkDeadline, check_person_link_admission_refusal,
    check_person_link_deadline_edge,
};
mod edge_host;
pub use edge_host::{HeldCentralTurn, PersonLinkEdgeHost};
mod held_turn_reads;
pub use held_turn_reads::check_person_reads_answer_while_a_write_holds_the_turn;
mod workspace_edges;
pub use workspace_edges::{
    WorkspaceListRefusalCase, check_held_create_serializes_floor_revision,
    check_workspace_list_refusal, list_workspace_page,
};

use super::{
    ADMIN_AUDIENCE, ALLOWED_WEB_ORIGIN, CLI_LINK_AUDIENCE, ISSUER, NOW_SECONDS, OWNER,
    OWNER_SUBJECT, POLICY, Person, WEB_LINK_AUDIENCE, fresh_request_id, sign,
};
use crate::{ConformanceResult as Result, fixture_link_reader::read_fixture_frame};
use central_link_protocol::PersonLinkCloseCode;
use futures_util::SinkExt;
use reqwest_websocket::{Message, RequestBuilderExt, WebSocket};
use serde_json::{Value, json};

mod create_workspace;
pub use create_workspace::{
    CreateCallCase, check_workspace_create, create as create_workspace_on_person_link,
};
pub mod engine_repair;
mod machine_revocation;
pub use machine_revocation::{
    REVOCATION_AUDIT, REVOCATION_READBACK, REVOKED_MACHINE_WORKSPACE, RevocationStored,
    RevokeCallCase, RevokeStoreFault, check_machine_revoke, check_machine_revoke_with_store_fault,
    check_revocation_audit, check_revocation_readback, revocation_allowance_seed,
    revoke_on_person_link, revoke_with_chosen_operation_id,
};
mod directory_walk_membership;
pub use directory_walk_membership::check_directory_walk_drops_a_workspace_removed_mid_walk;
mod joined_machine_page;
pub use joined_machine_page::check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget;
mod machine_allowance_bounds;
mod machine_allowance_refusals;
mod machine_link_admission;
mod machine_management;
mod machine_management_fixture;
mod membership_fixture;
pub use machine_management::{MachineManagementCase, check_machine_management};
mod revocation_journey;
pub use revocation_journey::RevocationJourney;
mod client_routes;
pub use client_routes::{
    LINK_SUBPROTOCOL, LinkRoute, check_client_route_allowlist, check_person_link_replay,
    client_link_bearer, refused_upgrade, upgrade_request,
};
mod route_gate;
pub use route_gate::check_link_request_gate;
#[cfg(feature = "ticket-authority-test-support")]
mod ticket_authority;
#[cfg(feature = "ticket-authority-test-support")]
pub use ticket_authority::{
    ColdTicketAuthorityHost, GenesisScenario, RouterTicketScene, TicketAuthorityHost,
    check_cold_central_rehydrates_open_feeds_across_eviction,
    check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held, check_ticket_genesis,
    check_ticket_issuance_refuses_a_scope_wider_than_one_ticket,
    check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds,
    check_workspace_capability_ticket_fences_and_reconnect_sync, issue_machine_capability_ticket,
    open_router_ticket_scene, owner_keys, owner_races,
};

const REVISIONS: &str = "/internal/organization-authorization-revisions";

pub struct PersonLinkFixture<'a> {
    pub client: &'a reqwest::Client,
    pub person_url: &'a str,
    pub machine_url: &'a str,
    pub organization: &'a str,
    pub machine_token: &'a str,
}

pub async fn check_person_link_admission(
    fixture: PersonLinkFixture<'_>,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
    advance: impl AsyncFn(u64) -> Result<()>,
) -> Result<()> {
    let mut person = Person::owner(fixture.organization, NOW_SECONDS)?;
    let normal = claims(&person, NOW_SECONDS, 100, 140)?;
    let mut wrong_audience = normal.clone();
    *wrong_audience
        .get_mut("aud")
        .ok_or("missing fixture audience")? = json!(ADMIN_AUDIENCE);
    let mut wrong_organization = normal.clone();
    *wrong_organization
        .get_mut("organization_id")
        .ok_or("missing fixture organization")? = json!("019f0000-0000-7000-8000-00000000c800");
    let mut expired = normal.clone();
    *expired.get_mut("exp").ok_or("missing fixture expiry")? = json!(NOW_SECONDS);
    let admin_token = person.token(NOW_SECONDS, &|_| {})?;
    let person_token = sign_bearer(&normal)?;
    // Only the owner's person floor is installed, so a member is not admitted.
    let non_member = person_link_bearer(
        &Person::member(fixture.organization, NOW_SECONDS)?,
        NOW_SECONDS,
        100,
        140,
    )?;

    install_floors(fixture.organization, &post).await?;
    check_non_upgrade_refused(&fixture, &person_token).await?;
    for (url, token, label) in [
        (fixture.person_url, non_member, "person without a floor"),
        (
            fixture.person_url,
            sign_bearer(&wrong_audience)?,
            "wrong audience",
        ),
        (
            fixture.person_url,
            sign_bearer(&wrong_organization)?,
            "wrong organization",
        ),
        (fixture.person_url, sign_bearer(&expired)?, "expired bearer"),
        (
            fixture.person_url,
            admin_token,
            "admin token on the person route",
        ),
        (
            fixture.person_url,
            fixture.machine_token.to_owned(),
            "machine token on the person route",
        ),
        (
            fixture.machine_url,
            person_token.clone(),
            "person token on the machine route",
        ),
    ] {
        let (status, body) = refused_upgrade(fixture.client, url, &token).await?;
        if status != 401 {
            return Err(format!("{label}: expected HTTP 401, got {status}").into());
        }
        if url == fixture.person_url && !body.is_empty() {
            return Err(format!("{label}: refused person upgrade must have an empty body").into());
        }
    }

    let mut snapshot = dial(fixture.client, fixture.person_url, &person_token).await?;
    let mut session = open_person(&fixture, &person, NOW_SECONDS, 140, 120).await?;
    let mut superseded = open_person(&fixture, &person, NOW_SECONDS, 170, 180).await?;
    expect_pong(&mut snapshot).await?;
    let mut machine = dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
    let machine_welcome = read(&mut machine, "machine Welcome").await?;
    if !matches!(machine_welcome, Message::Text(text) if text.starts_with("{\"kind\":\"welcome\""))
    {
        return Err("machine bearer lost its existing machine Welcome".into());
    }
    expect_pong(&mut machine).await?;

    advance(60).await?;
    expect_pong(&mut snapshot).await?;
    advance(40).await?;
    send_handled_call(&mut snapshot).await?;
    expect_reconnect(&mut snapshot, "snapshot expiry").await?;
    advance(20).await?;
    send_handled_call(&mut session).await?;
    expect_reconnect(&mut session, "session expiry").await?;

    expect_http(
        post(REVISIONS, &person_revision(fixture.organization, 5), vec![]).await?,
        200,
        "person revision",
    )?;
    expect_reconnect(&mut superseded, "pushed person revision").await?;
    person.revision = 5;
    let mut organization_socket =
        open_person(&fixture, &person, NOW_SECONDS + 120, 100, 140).await?;
    expect_http(
        post(
            REVISIONS,
            &organization_revision(fixture.organization, 4),
            vec![],
        )
        .await?,
        200,
        "organization revision",
    )?;
    expect_reconnect(&mut organization_socket, "pushed organization revision").await
}

/// A valid person bearer that does not ask for a WebSocket, or asks with the
/// wrong method, is refused with 405 and admits nothing.
async fn check_non_upgrade_refused(fixture: &PersonLinkFixture<'_>, token: &str) -> Result<()> {
    let carried = format!("{LINK_SUBPROTOCOL}, bearer.{token}");
    let plain_get = fixture
        .client
        .get(fixture.person_url)
        .header("origin", ALLOWED_WEB_ORIGIN)
        .header("sec-websocket-protocol", &carried)
        .send()
        .await?;
    let plain_post = fixture
        .client
        .post(fixture.person_url)
        .header("origin", ALLOWED_WEB_ORIGIN)
        .header("sec-websocket-protocol", &carried)
        .send()
        .await?;
    for (refused, label) in [(plain_get, "GET without an upgrade"), (plain_post, "POST")] {
        if refused.status().as_u16() != 405 {
            return Err(format!("{label}: expected HTTP 405, got {}", refused.status()).into());
        }
    }
    Ok(())
}

pub async fn install_floors(
    organization: &str,
    post: &impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
) -> Result<()> {
    expect_http(
        post(REVISIONS, &organization_revision(organization, 3), vec![]).await?,
        200,
        "organization floor",
    )?;
    expect_http(
        post(REVISIONS, &person_revision(organization, 4), vec![]).await?,
        200,
        "person floor",
    )
}

fn organization_revision(organization: &str, revision: u8) -> Value {
    json!({"kind":"organization", "organizationId":organization, "revision":revision,
        "state":"active","permissionPolicyDigest":POLICY})
}

fn person_revision(organization: &str, revision: u8) -> Value {
    json!({"kind":"person","organizationId":organization,"personId":OWNER,
        "subjectId":OWNER_SUBJECT,"revision":revision,"state":"active"})
}

fn claims(person: &Person, now: i64, snapshot: i64, session: i64) -> Result<Value> {
    client_claims(person, LinkRoute::Web, now, snapshot, session)
}

/// The claims Sign-in mints for `route`'s bearer: its audience and token profile.
fn client_claims(
    person: &Person,
    route: LinkRoute,
    now: i64,
    snapshot: i64,
    session: i64,
) -> Result<Value> {
    let (audience, profile) = match route {
        LinkRoute::Web => (WEB_LINK_AUDIENCE, "person-ws-web"),
        LinkRoute::Cli => (CLI_LINK_AUDIENCE, "person-ws-cli"),
        LinkRoute::Machine => return Err("a person bearer names a person route".into()),
    };
    Ok(json!({
        "iss":ISSUER, "aud":audience, "sub":person.id, "sid":person.session,
        "iat":now-1, "exp":now+59, "jti":fresh_request_id(now)?, "token_profile":profile,
        "organization_id":person.organization, "authorization_subject_id":person.subject,
        "person_revision":person.revision, "organization_revision":person.organization_revision,
        "permission_policy_digest":person.policy_digest, "permissions":person.permissions,
        "session_expires_at_ms":(now+session)*1000, "authorization_snapshot_at_ms":now*1000,
        "authorization_snapshot_valid_until_ms":(now+snapshot)*1000,
        "second_factor_at":person.second_factor_at,
        "second_factor_method":person.second_factor_at.map(|_| "totp"),
    }))
}

fn sign_bearer(claims: &Value) -> Result<String> {
    sign(
        &json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"}),
        claims,
        7,
    )
}

pub fn person_link_bearer(
    person: &Person,
    now: i64,
    snapshot: i64,
    session: i64,
) -> Result<String> {
    sign_bearer(&claims(person, now, snapshot, session)?)
}

pub async fn open_person(
    fixture: &PersonLinkFixture<'_>,
    person: &Person,
    now: i64,
    snapshot: i64,
    session: i64,
) -> Result<WebSocket> {
    dial(
        fixture.client,
        fixture.person_url,
        &person_link_bearer(person, now, snapshot, session)?,
    )
    .await
}

/// Opens a socket on `url`'s route with the bearer carried as that route
/// requires. A person route must answer with exactly the constant subprotocol.
pub async fn dial(client: &reqwest::Client, url: &str, token: &str) -> Result<WebSocket> {
    let route = LinkRoute::of(url)?;
    let request = match route {
        LinkRoute::Machine => client.get(url).bearer_auth(token).upgrade(),
        LinkRoute::Web => client
            .get(url)
            .header("origin", ALLOWED_WEB_ORIGIN)
            .upgrade()
            .protocols([LINK_SUBPROTOCOL.to_owned(), format!("bearer.{token}")]),
        LinkRoute::Cli => client
            .get(url)
            .upgrade()
            .protocols([LINK_SUBPROTOCOL.to_owned(), format!("bearer.{token}")]),
    };
    let response = request.send().await?;
    let echoed: Vec<_> = response
        .headers()
        .get_all("sec-websocket-protocol")
        .iter()
        .map(|value| value.to_str().unwrap_or("\u{fffd}").to_owned())
        .collect();
    let expected: &[&str] = if route == LinkRoute::Machine {
        &[]
    } else {
        &[LINK_SUBPROTOCOL]
    };
    if echoed != expected {
        return Err(format!(
            "the 101 must name exactly {expected:?} as its subprotocol, got {} values",
            echoed.len()
        )
        .into());
    }
    Ok(response.into_websocket().await?)
}

pub fn expect_http(
    (status, _): (u16, Vec<u8>),
    expected: u16,
    operation: &'static str,
) -> Result<()> {
    if status != expected {
        return Err(format!("{operation}: expected HTTP {expected}, got {status}").into());
    }
    Ok(())
}

pub async fn read(socket: &mut WebSocket, expected: &'static str) -> Result<Message> {
    Ok(read_fixture_frame(socket, expected)
        .await?
        .ok_or(expected)??)
}

async fn send_ping(socket: &mut WebSocket) -> Result<()> {
    socket.send(Message::Text("ping".to_owned())).await?;
    Ok(())
}

async fn expect_pong(socket: &mut WebSocket) -> Result<()> {
    send_ping(socket).await?;
    if !matches!(read(socket, "Pong").await?, Message::Text(text) if text == "pong") {
        return Err("current connection did not answer Ping".into());
    }
    Ok(())
}

async fn expect_reconnect(socket: &mut WebSocket, expected: &'static str) -> Result<()> {
    let frame = read(socket, expected).await?;
    if !matches!(frame, Message::Close { code, .. } if u16::from(code) == PersonLinkCloseCode::Reconnect.code())
    {
        return Err(format!("{expected}: expected reconnect close, got {frame:?}").into());
    }
    Ok(())
}

async fn send_handled_call(socket: &mut WebSocket) -> Result<()> {
    let frame = json!({
        "kind": "callCentral",
        "correlationId": "019f0000-0000-7000-8000-00000000c807",
        "request": {"call":"fixtureUnavailable","envelope":{"target":{},"body":{}}},
    });
    socket.send(Message::Text(frame.to_string())).await?;
    Ok(())
}

pub async fn check_workspace_list(
    fixture: PersonLinkFixture<'_>,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
) -> Result<()> {
    use central_link_protocol::{
        CentralLinkRpc, DataFrame, LinkFrame, LinkRequest, ReplyPayload, RequestPayload,
        TypedCallResult,
        person_link_rpc::{
            ListOrganizationWorkspaces, ListOrganizationWorkspacesRpc, OrganizationWorkspaceState,
        },
    };
    use fleet_rpc::Envelope;
    use workspace_model::{
        Caller, RefusalReason,
        central_mail::{CentralMailRefusal, CentralMailResult},
    };
    let organization = fixture.organization;
    let person = Person::owner(organization, NOW_SECONDS)?;
    install_floors(organization, &post).await?;
    let first = (
        fresh_request_id(NOW_SECONDS)?,
        "First person-link workspace",
    );
    let second = (
        fresh_request_id(NOW_SECONDS)?,
        "Second person-link workspace",
    );
    let mut socket = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
    for (serial, (create_id, name)) in [(101, &first), (102, &second)] {
        create_workspace::expect_created(
            &create_workspace::create(&mut socket, organization, create_id, name, serial).await?,
            create_id,
            name,
        )?;
    }
    let operation: workspace_ids::RequestId = fresh_request_id(NOW_SECONDS)?.parse()?;
    let list = |serial, after| -> Result<LinkFrame> {
        Ok(LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation(serial)?,
            request: Box::new(ListOrganizationWorkspacesRpc::request(Envelope {
                target: organization.to_owned().try_into()?,
                body: ListOrganizationWorkspaces {
                    operation_id: operation.clone(),
                    after,
                    limit: 1u16.try_into()?,
                },
            })),
        }))
    };
    let mut cursor: Option<workspace_ids::WorkspaceId> = None;
    for (serial, (id, name), expected_next) in [
        (1, &first, Some(first.0.as_str())),
        (2, &first, Some(first.0.as_str())),
        (6, &second, None),
    ] {
        let after = if expected_next.is_some() {
            None
        } else {
            cursor.take()
        };
        send_frame(&mut socket, list(serial, after)?).await?;
        let LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }) = read_wire(&mut socket, "person workspace list").await?
        else {
            return Err("expected a correlated workspace-list answer".into());
        };
        let TypedCallResult::Answered { reply } = *result else {
            return Err("authorized workspace list was refused".into());
        };
        let answer = ListOrganizationWorkspacesRpc::take_reply(reply).ok_or("wrong list reply")?;
        if correlation_id != correlation(serial)?
            || answer.target.as_str() != organization
            || !matches!(answer.body.workspaces.as_slice(), [one]
                if one.workspace.workspace_id.as_str() == id.as_str()
                    && one.workspace.name.as_str() == *name
                    && one.workspace.description.as_str().is_empty()
                    && one.workspace.state == OrganizationWorkspaceState::Active
                    // The creator is each workspace's first manager.
                    && one.caller_membership
                        == central_link_protocol::person_link_rpc::CallerWorkspaceMembership::ActiveManager)
            || answer
                .body
                .next
                .as_ref()
                .map(workspace_ids::WorkspaceId::as_str)
                != expected_next
        {
            return Err("list did not return the expected directory row and cursor".into());
        }
        cursor = answer.body.next;
    }

    let machine_id = "019f0000-0000-7000-8000-00000000c808".parse()?;
    let session = workspace_ids::SessionRef {
        machine_id,
        session_id: "person-link-fenced-machine-call".parse()?,
    };
    let message = LinkRequest::new(
        correlation(3)?,
        Caller::Session(session.clone()),
        RequestPayload::Mail(serde_json::from_value(json!({
            "requestId":fresh_request_id(NOW_SECONDS)?,
            "operation":{"kind":"sendMessage","to":session,"body":"must not send","delivery":"queue","replyTo":null,"sentAt":chrono::DateTime::from_timestamp(NOW_SECONDS, 0)},
        }))?),
    )?;
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::Request {
            request: Box::new(message),
        }),
    )
    .await?;
    if read_wire(&mut socket, "person message refusal").await?
        != (LinkFrame::Data(DataFrame::Reply {
            correlation_id: correlation(3)?,
            result: Box::new(ReplyPayload::Mail(CentralMailResult::Refused(
                CentralMailRefusal::Workspace(RefusalReason::WorkspaceNotAllowed),
            ))),
        }))
    {
        return Err("person credential changed the machine-message refusal".into());
    }
    send_frame(&mut socket, LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation(4)?,
        request: Box::new(serde_json::from_value(json!({
            "call":"registerRun","envelope":{"target":{"organizationId":organization},"body":{"routerRun":"019f0000-0000-7000-8000-00000000c804"}}
        }))?),
    })).await?;
    check_wrong_target(&mut socket, 4).await?;
    let mut machine = dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
    if !matches!(
        read_wire(&mut machine, "machine Welcome").await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("machine link did not welcome its own credential".into());
    }
    send_frame(&mut machine, list(5, None)?).await?;
    check_wrong_target(&mut machine, 5).await?;
    engine_repair::check_machine_isolation(&mut machine, organization).await?;
    expect_pong(&mut machine).await
}

fn correlation(serial: u16) -> Result<central_link_protocol::CorrelationId> {
    Ok(format!("019f0000-0000-7000-8000-{serial:012x}").parse()?)
}

async fn send_frame(socket: &mut WebSocket, frame: central_link_protocol::LinkFrame) -> Result<()> {
    let text = central_link_protocol::encode_text(
        &frame,
        central_link_protocol::FrameDirection::ToCentral,
    )?;
    socket.send(Message::Text(text)).await?;
    Ok(())
}

async fn read_wire(
    socket: &mut WebSocket,
    expected: &'static str,
) -> Result<central_link_protocol::LinkFrame> {
    let Message::Text(text) = read(socket, expected).await? else {
        return Err(format!("expected WSS text for {expected}").into());
    };
    Ok(central_link_protocol::decode_text(
        &text,
        central_link_protocol::FrameDirection::ToRouter,
    )?)
}

async fn check_wrong_target(socket: &mut WebSocket, serial: u16) -> Result<()> {
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    if read_wire(socket, "wrong-principal typed reply").await?
        != (LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: correlation(serial)?,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            }),
        }))
    {
        return Err("wrong principal entered a typed operation".into());
    }
    Ok(())
}
