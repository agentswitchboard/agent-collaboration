//! Exercise the production owner RPC, including the signed bearer and durable feed.
use super::super::{
    client_claims,
    organization_reads::{call_reply, expect_call},
    sign_bearer,
};
use super::{
    FIRST_MACHINE, FIRST_NAME, FeedSocket, LinkRoute, NOW_SECONDS, Person, TicketAuthorityHost,
    add_member_as_operator, create, dial, enroll, expect_created, fresh_request_id,
    genesis::request, install_member_floor, install_owner_floors, issued,
    key_rotation::expect_key_event, machine_token, manager, open, ready,
};
use crate::ConformanceResult as Result;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};
use std::time::Duration;
use workspace_ids::{MachineId, TicketAuthoritySyncId};

pub(super) const CALL: &str = "organizationTicketSigningKeys";
const STATE: &str = "SELECT json_array(status,genesis_kid) FROM ticket_signing_genesis_state";
const EVENTS: &str = "SELECT json_array(event_kind) FROM central_revocation_log WHERE event_kind LIKE 'ticket_key_%' ORDER BY seq";

pub(super) async fn socket(
    host: &impl TicketAuthorityHost,
    now: i64,
    method: &str,
    age: i64,
    owner: bool,
    route: LinkRoute,
    gateway: bool,
) -> Result<WebSocket> {
    let org = host.organization();
    let person = if owner {
        Person::witnessing_owner(org, now)?
    } else {
        Person::member(org, now)?
    };
    let mut claims = client_claims(&person, route, now, 250, 300)?;
    let fields = claims.as_object_mut().ok_or("claims must be a record")?;
    if gateway {
        fields.insert("token_profile".into(), json!("person-ws-tui-gateway"));
        fields.insert("target_machine_id".into(), json!(FIRST_MACHINE));
    }
    fields.insert(
        "second_factor_at".into(),
        if method.is_empty() {
            Value::Null
        } else {
            json!(now - age)
        },
    );
    fields.insert(
        "second_factor_method".into(),
        if method.is_empty() {
            Value::Null
        } else {
            json!(method)
        },
    );
    dial(
        host.public_client(),
        &route.sibling(&host.person_url(org))?,
        &sign_bearer(&claims)?,
    )
    .await
}

pub async fn call(
    host: &impl TicketAuthorityHost,
    now: i64,
    age: i64,
    body: Value,
) -> Result<Value> {
    let mut link = socket(host, now, "passkey", age, true, LinkRoute::Web, false).await?;
    call_reply(&mut link, 1, host.organization(), CALL, body).await
}

pub fn write(now: i64, op: &str, kid: Option<&str>) -> Result<Value> {
    let mut body = json!({"operation":op,"operationId":fresh_request_id(now)?});
    if let Some(id) = kid {
        body.as_object_mut()
            .ok_or("expected operation")?
            .insert("kid".into(), json!(id));
    }
    Ok(body)
}

/// Assert the entire Web reply, including link-level refusals without a body.
pub async fn expect_web_owner_result(
    host: &impl TicketAuthorityHost,
    passkey_age: Option<i64>,
    request: Value,
    expected: Value,
) -> Result<()> {
    let (method, age) = match passkey_age {
        Some(age) => ("passkey", age),
        None => ("", 0),
    };
    let mut link = socket(host, NOW_SECONDS, method, age, true, LinkRoute::Web, false).await?;
    expect_call(&mut link, 1, host.organization(), CALL, request, expected).await
}

pub async fn setup(host: &impl TicketAuthorityHost) -> Result<()> {
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let org = host.organization();
    let mut managing = open(host, &manager(org)?).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut managing, org, &workspace, FIRST_NAME, 1).await?,
        &workspace,
        FIRST_NAME,
    )?;
    add_member_as_operator(&mut managing, org, &workspace, 2).await?;
    let enrollment = enroll(host, FIRST_MACHINE, &[&workspace]).await?;
    let token = machine_token(
        org,
        FIRST_MACHINE,
        &enrollment.enrollment,
        NOW_SECONDS,
        enrollment.grant_expires_at,
    )?;
    let mut machine = dial(
        host.public_client(),
        &LinkRoute::Machine.sibling(&host.person_url(org))?,
        &token,
    )
    .await?;
    assert!(matches!(
        super::super::read_wire(&mut machine, "machine Welcome").await?,
        central_link_protocol::LinkFrame::Data(central_link_protocol::DataFrame::Welcome { .. })
    ));
    deny_link(&mut machine, org).await
}

async fn deny_link(link: &mut WebSocket, org: &str) -> Result<()> {
    expect_call(
        link,
        3,
        org,
        CALL,
        json!({"operation":"list"}),
        json!({"kind":"refused","reason":{"kind":"notPermitted"}}),
    )
    .await
}

async fn refusals(host: &impl TicketAuthorityHost) -> Result<()> {
    let org = host.organization();
    for gateway in [false, true] {
        let mut link = socket(
            host,
            NOW_SECONDS,
            "passkey",
            0,
            true,
            LinkRoute::Cli,
            gateway,
        )
        .await?;
        deny_link(&mut link, org).await?;
    }
    let mut member = socket(
        host,
        NOW_SECONDS,
        "passkey",
        0,
        false,
        LinkRoute::Web,
        false,
    )
    .await?;
    for (serial, body) in [
        (1, json!({"operation":"list"})),
        (2, write(NOW_SECONDS, "stage", None)?),
    ] {
        assert_eq!(
            call_reply(&mut member, serial, org, CALL, body).await?,
            json!({"result":"refused","reason":{"kind":"notPermitted"}})
        );
    }
    for (method, age) in [
        ("app", 1),
        ("totp", 1),
        ("recoveryCode", 0),
        ("passkey", 61),
        ("", 0),
    ] {
        let mut link = socket(host, NOW_SECONDS, method, age, true, LinkRoute::Web, false).await?;
        if method.is_empty() {
            assert_eq!(
                call_reply(&mut link, 1, org, CALL, json!({"operation":"list"})).await?,
                json!({"result":"listed","nowMs":NOW_SECONDS*1000,"stageIntervalMs":600000,"retireSkewMs":30000,"keys":[]})
            );
        }
        assert_eq!(
            call_reply(&mut link, 2, org, CALL, write(NOW_SECONDS, "stage", None)?).await?,
            json!({"result":"refused","reason":{"kind":"freshPasskeyRequired","withinSeconds":60}})
        );
    }
    assert!(host.rows(EVENTS).await?.is_empty());
    Ok(())
}

async fn subscriber(
    host: &impl TicketAuthorityHost,
    now: i64,
) -> Result<(FeedSocket, TicketAuthoritySyncId)> {
    let mut feed = FeedSocket::new(socket(host, now, "", 0, false, LinkRoute::Cli, false).await?);
    let sync = ready(feed.subscribe(&FIRST_MACHINE.parse()?).await?)?;
    Ok((feed, sync))
}

pub async fn duplicate_stage(host: &impl TicketAuthorityHost) -> Result<String> {
    let stage = write(NOW_SECONDS, "stage", None)?;
    let (mut feed, sync) = subscriber(host, NOW_SECONDS).await?;
    let connect = || {
        socket(
            host,
            NOW_SECONDS,
            "passkey",
            30,
            true,
            LinkRoute::Web,
            false,
        )
    };
    let mut left = connect().await?;
    let mut right = connect().await?;
    let (a, b) = tokio::try_join!(
        call_reply(&mut left, 1, host.organization(), CALL, stage.clone()),
        call_reply(&mut right, 2, host.organization(), CALL, stage.clone())
    )?;
    assert_eq!(a, b);
    assert_eq!(a.pointer("/result").ok_or("missing /result")?, "staged");
    let kid = a
        .pointer("/key/kid")
        .ok_or("missing /key/kid")?
        .as_str()
        .ok_or("missing staged id")?;
    assert_eq!(
        a.pointer("/key/earliestActivateAtMs")
            .ok_or("missing /key/earliestActivateAtMs")?,
        (NOW_SECONDS + 600) * 1000
    );
    expect_key_event(&feed.next_push(&sync).await?, "staged", kid, "stage wake")?;
    assert_eq!(host.rows(EVENTS).await?, [json!(["ticket_key_staged"])]);
    assert_eq!(
        host.rows("SELECT json_array(id) FROM ticket_signing_keys")
            .await?,
        [json!([kid])]
    );
    assert_eq!(call(host, NOW_SECONDS, 61, stage.clone()).await?, a);
    let conflict = json!({"operation":"revoke","operationId":stage.pointer("/operationId").ok_or("missing /operationId")?,"kid":kid});
    assert_eq!(
        call(host, NOW_SECONDS, 61, conflict)
            .await?
            .pointer("/reason")
            .ok_or("missing /reason")?,
        &json!({"kind":"operationConflict"})
    );
    assert_eq!(
        call(host, NOW_SECONDS, 0, write(NOW_SECONDS, "stage", None)?)
            .await?
            .pointer("/reason")
            .ok_or("missing /reason")?,
        &json!({"kind":"stagedKeyAlreadyExists","kid":kid})
    );
    Ok(kid.to_owned())
}

pub async fn lifecycle(
    host: &impl TicketAuthorityHost,
    after_stage: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    host.execute("DELETE FROM ticket_signing_genesis_state", &[])
        .await?;
    setup(host).await?;
    refusals(host).await?;
    let first = duplicate_stage(host).await?;
    after_stage().await?;
    let now = NOW_SECONDS + 600;
    host.advance(Duration::from_millis(599999)).await?;
    let activation = write(now - 1, "activate", Some(&first))?;
    assert_eq!(
        call(host, now - 1, 0, activation.clone())
            .await?
            .pointer("/reason")
            .ok_or("missing /reason")?,
        &json!({"kind":"stageIntervalNotElapsed","kid":first,"earliestActivateAtMs":now*1000})
    );
    host.advance(Duration::from_millis(1)).await?;
    let active = call(host, now, 0, activation).await?;
    assert_eq!(
        active.pointer("/result").ok_or("missing /result")?,
        "activated"
    );
    assert_eq!(
        active
            .pointer("/gracedPreviousKid")
            .ok_or("missing /gracedPreviousKid")?,
        &Value::Null
    );
    let machine: MachineId = FIRST_MACHINE.parse()?;
    assert_eq!(
        issued(request(host, &machine, now).await?)?.kid.as_str(),
        first
    );
    let staged = call(host, now, 0, write(now, "stage", None)?).await?;
    let second = staged
        .pointer("/key/kid")
        .ok_or("missing /key/kid")?
        .as_str()
        .ok_or("missing rotation stage")?;
    host.advance(Duration::from_secs(600)).await?;
    let now = now + 600;
    let last = issued(request(host, &machine, now).await?)?;
    assert_eq!(last.kid.as_str(), first);
    let (mut feed, sync) = subscriber(host, now).await?;
    let activated = call(host, now, 0, write(now, "activate", Some(second))?).await?;
    assert_eq!(
        activated
            .pointer("/gracedPreviousKid")
            .ok_or("missing /gracedPreviousKid")?,
        first.as_str()
    );
    expect_key_event(&feed.next_push(&sync).await?, "graced", &first, "rotation")?;
    expect_key_event(
        &feed.next_push(&sync).await?,
        "activated",
        second,
        "rotation",
    )?;
    let cutoff = i64::try_from(last.expires_at_ms)? + 30000;
    host.advance(Duration::from_millis((cutoff - now * 1000).try_into()?))
        .await?;
    let now = cutoff / 1000;
    let retire = write(now, "retire", Some(&first))?;
    assert_eq!(
        call(host, now, 0, retire.clone())
            .await?
            .pointer("/reason")
            .ok_or("missing /reason")?,
        &json!({"kind":"retireWindowNotElapsed","kid":first,"earliestRetireAtMs":cutoff+1})
    );
    host.advance(Duration::from_millis(1)).await?;
    assert_eq!(
        call(host, now, 0, retire)
            .await?
            .pointer("/result")
            .ok_or("missing /result")?,
        "retired"
    );
    assert_eq!(
        issued(request(host, &machine, now).await?)?.kid.as_str(),
        second
    );
    let (mut feed, sync) = subscriber(host, now).await?;
    assert_eq!(
        call(host, now, 0, write(now, "revoke", Some(second))?)
            .await?
            .pointer("/result")
            .ok_or("missing /result")?,
        "revoked"
    );
    expect_key_event(
        &feed.next_push(&sync).await?,
        "revoked",
        second,
        "emergency",
    )?;
    assert!(matches!(
        request(host, &machine, now).await?,
        super::IssueMachineCapabilityTicketResult::Refused {
            reason: super::IssueMachineCapabilityTicketRefusal::IssuanceUnavailable {}
        }
    ));
    let mut link = socket(host, now, "", 0, true, LinkRoute::Web, false).await?;
    let list = call_reply(
        &mut link,
        1,
        host.organization(),
        CALL,
        json!({"operation":"list"}),
    )
    .await?;
    assert_eq!(
        list.pointer("/keys/0/lifecycle")
            .ok_or("missing /keys/0/lifecycle")?,
        "revoked"
    );
    assert_eq!(
        list.pointer("/keys/1/lifecycle")
            .ok_or("missing /keys/1/lifecycle")?,
        "retired"
    );
    let audit = call_reply(
        &mut link,
        2,
        host.organization(),
        "readOrganizationChangeRecords",
        json!({"limit":100}),
    )
    .await?;
    let records = audit
        .pointer("/records")
        .ok_or("missing /records")?
        .as_array()
        .ok_or("missing audit")?;
    for (kind, kid) in [
        ("Staged", first.as_str()),
        ("Activated", &first),
        ("Staged", second),
        ("Activated", second),
        ("Retired", &first),
        ("Revoked", second),
    ] {
        assert_eq!(
            records
                .iter()
                .filter(
                    |row| row.get("kind") == Some(&json!(format!("ticketSigningKey{kind}")))
                        && row.get("targetId") == Some(&json!(kid))
                        && row.pointer("/origin/permissionChecked")
                            == Some(&json!("workspace:joinAny"))
                )
                .count(),
            1
        );
    }
    assert!(host.rows(STATE).await?.is_empty());
    Ok(())
}

pub async fn lost_answer(
    host: &impl TicketAuthorityHost,
    arm: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    setup(host).await?;
    let kid = duplicate_stage(host).await?;
    let (mut feed, sync) = subscriber(host, NOW_SECONDS).await?;
    let mut link = socket(host, NOW_SECONDS, "passkey", 0, true, LinkRoute::Web, false).await?;
    let revoke = write(NOW_SECONDS, "revoke", Some(&kid))?;
    arm().await?;
    let frame = json!({"kind":"callCentral","correlationId":fresh_request_id(NOW_SECONDS)?,"request":{"call":CALL,"envelope":{"target":host.organization(),"body":revoke}}});
    link.send(Message::Text(frame.to_string())).await?;
    expect_key_event(
        &feed.next_push(&sync).await?,
        "revoked",
        &kid,
        "lost answer",
    )?;
    let received =
        crate::fixture_link_reader::read_fixture_frame(&mut link, "lost response").await?;
    assert!(matches!(
        received,
        None | Some(Ok(Message::Close { .. }) | Err(_))
    ));
    host.advance(Duration::from_secs(61)).await?;
    let replay = call(host, NOW_SECONDS + 61, 61, revoke).await?;
    assert_eq!(
        replay.pointer("/result").ok_or("missing /result")?,
        "revoked"
    );
    assert_eq!(
        replay
            .pointer("/key/revokedAtMs")
            .ok_or("missing /key/revokedAtMs")?,
        NOW_SECONDS * 1000
    );
    assert_eq!(host.rows(EVENTS).await?.len(), 2);
    Ok(())
}

pub async fn unavailable_rollback(host: &impl TicketAuthorityHost) -> Result<()> {
    setup(host).await?;
    let kid = duplicate_stage(host).await?;
    let (mut feed, sync) = subscriber(host, NOW_SECONDS).await?;
    // This unwoken event is visible only if the failed revoke wakes the feed.
    let silent = host.stage_ticket_signing_key().await?;
    let revoke = write(NOW_SECONDS, "revoke", Some(&kid))?;
    // An audit uniqueness failure reaches DoSerializedTx as StoreFailure::Unavailable
    // after the lifecycle update and event insert. Both must roll back.
    host.execute("INSERT INTO signin_change_records (id,request_id,kind,origin,target_id,created_at,updated_at) VALUES (?,?,'stampRenewed','automatic',?,1,1)",&[&fresh_request_id(NOW_SECONDS)?,revoke.pointer("/operationId").ok_or("missing /operationId")?.as_str().ok_or("missing operation id")?,&kid]).await?;
    let mut link = socket(host, NOW_SECONDS, "passkey", 0, true, LinkRoute::Web, false).await?;
    expect_call(
        &mut link,
        1,
        host.organization(),
        CALL,
        revoke,
        json!({"kind":"refused","reason":{"kind":"centralFault"}}),
    )
    .await?;
    expect_key_event(
        &feed.next_push(&sync).await?,
        "staged",
        &silent,
        "rollback wake",
    )?;
    assert_eq!(
        host.rows(EVENTS).await?,
        [json!(["ticket_key_staged"]), json!(["ticket_key_staged"])]
    );
    assert_eq!(
        host.rows("SELECT json_array(lifecycle) FROM ticket_signing_keys")
            .await?,
        [json!(["staged"]), json!(["staged"])]
    );
    Ok(())
}
