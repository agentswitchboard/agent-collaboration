//! Engine repair through a signed CLI socket, with independent owning-store readback.
use super::{
    LinkRoute, NOW_SECONDS, Person, PersonLinkEdgeHost, client_claims, correlation, dial,
    edge_host::install_owner_floors, fresh_request_id, read, read_wire, send_frame, sign_bearer,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    CentralCall, CentralCallReply, DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult,
};
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};

const FIRST: &str = "019f0000-0000-7000-8000-00000000e101";
const SECOND: &str = "019f0000-0000-7000-8000-00000000e102";
const HIDDEN: &str = "019f0000-0000-7000-8000-00000000e100";
const STAMP: &str = "2026-01-01T00:00:00.000Z";
const ATTEMPTS: &str = "SELECT json_array(attempt_id,machine_kind,subject_key,state,failure_count,retired_at,updated_at) FROM engine_work_attempts ORDER BY attempt_id";
const RECEIPTS: &str = "SELECT json_array(request_id,caller,content_digest,answer,created_at,updated_at) FROM runtime_request_log ORDER BY request_id";
const WAKES: &str =
    "SELECT json_array(wake_id,state,updated_at) FROM automation_wakes ORDER BY wake_id";

async fn setup(host: &impl PersonLinkEdgeHost) -> Result<Person> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let mut owner = Person::owner(host.organization(), NOW_SECONDS)?;
    owner.permissions.push("organization:repairWork".to_owned());
    Ok(owner)
}

async fn connect(
    host: &impl PersonLinkEdgeHost,
    person: &Person,
    gateway: bool,
) -> Result<WebSocket> {
    let mut claims = client_claims(person, LinkRoute::Cli, NOW_SECONDS, 100, 140)?;
    if gateway {
        let fields = claims.as_object_mut().ok_or("missing gateway claims")?;
        fields.insert("token_profile".to_owned(), json!("person-ws-tui-gateway"));
        fields.insert(
            "target_machine_id".to_owned(),
            json!("019f0000-0000-7000-8000-00000000e155"),
        );
    }
    let url = LinkRoute::Cli.sibling(&host.person_url(host.organization()))?;
    dial(host.public_client(), &url, &sign_bearer(&claims)?).await
}

async fn seed(host: &impl PersonLinkEdgeHost, id: &str, kind: &str) -> Result<()> {
    host.execute("INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,last_failure,first_failed_at,last_failed_at,retired_at,created_at,updated_at) VALUES (?1,?2,?1,'retired',2,'statement_rejected',?3,?3,?3,?3,?3)",&[id,kind,STAMP]).await
}

async fn wake(host: &impl PersonLinkEdgeHost, id: &str, state: &str) -> Result<()> {
    host.execute("INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES (?1,'unreadable','2026-01-01T00:05:00.000Z','wake',?2,?3,?3)",&[id,state,STAMP]).await
}

async fn snapshot(host: &impl PersonLinkEdgeHost) -> Result<[Vec<Value>; 3]> {
    Ok([
        host.rows(ATTEMPTS).await?,
        host.rows(RECEIPTS).await?,
        host.rows(WAKES).await?,
    ])
}

fn mutation(action: &str, attempt: &str, operation: &str) -> Value {
    json!({"operation":action,"operationId":operation,"attemptId":attempt})
}

fn frame(org: &str, body: Value, serial: u16) -> Result<LinkFrame> {
    let request: CentralCall = serde_json::from_value(
        json!({"call":"engineRepair","envelope":{"target":org,"body":body}}),
    )?;
    Ok(LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation(serial)?,
        request: Box::new(request),
    }))
}

pub(super) async fn check_machine_isolation(socket: &mut WebSocket, org: &str) -> Result<()> {
    send_frame(socket, frame(org, json!({"operation":"health"}), 7)?).await?;
    super::check_wrong_target(socket, 7).await
}

struct Client<'org> {
    socket: WebSocket,
    org: &'org str,
    serial: u16,
}

impl<'org> Client<'org> {
    async fn open(host: &'org impl PersonLinkEdgeHost, person: &Person) -> Result<Self> {
        Ok(Self {
            socket: connect(host, person, false).await?,
            org: host.organization(),
            serial: 10,
        })
    }

    async fn send(&mut self, body: Value) -> Result<()> {
        self.serial += 1;
        send_frame(&mut self.socket, frame(self.org, body, self.serial)?).await
    }

    async fn result(&mut self, body: Value) -> Result<TypedCallResult<CentralCallReply>> {
        self.send(body).await?;
        let LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }) = read_wire(&mut self.socket, "engine repair").await?
        else {
            return Err("missing repair reply".into());
        };
        if correlation_id != correlation(self.serial)? {
            return Err("repair correlation changed".into());
        }
        Ok(*result)
    }

    async fn answer(&mut self, body: Value) -> Result<Value> {
        match self.result(body).await? {
            TypedCallResult::Answered {
                reply: CentralCallReply::EngineRepair(envelope),
            } if envelope.target.as_str() == self.org => Ok(serde_json::to_value(envelope.body)?),
            other => Err(format!("expected organization repair answer, received {other:?}").into()),
        }
    }

    async fn expect(&mut self, request: &Value, expected: Value) -> Result<()> {
        let actual = self.answer(request.clone()).await?;
        if actual != expected {
            return Err(format!("repair {request} expected {expected}, got {actual}").into());
        }
        Ok(())
    }

    async fn corrupt(&mut self, request: Value) -> Result<()> {
        if self.result(request).await?
            != (TypedCallResult::Refused {
                reason: LinkCallRefusal::CentralFault,
            })
        {
            return Err("corrupt storage leaked onto the repair wire".into());
        }
        Ok(())
    }
}

pub async fn reads(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let mut owner = setup(host).await?;
    owner.second_factor_at = Some(NOW_SECONDS - 3601);
    let mut client = Client::open(host, &owner).await?;
    seed(host, HIDDEN, "engine_probe").await?;
    seed(host, FIRST, "wake_timer").await?;
    seed(host, SECOND, "automation_timer").await?;
    let health = client.answer(json!({"operation":"health"})).await?;
    let kinds = health
        .get("kinds")
        .and_then(Value::as_array)
        .ok_or("missing kinds")?;
    if kinds.len() != 11
        || health.get("result") != Some(&json!("health"))
        || health.get("alarmMissing") != Some(&Value::Bool(false))
        || health.get("alarmAtMillis") != Some(&Value::Null)
    {
        return Err(format!("unexpected engine health {health}").into());
    }
    for name in [
        "s4aWake",
        "s4aWakeDelivery",
        "wakeTimer",
        "automationTimer",
        "directMessage",
        "systemMessageExpiry",
        "noticeWindow",
        "s4bSchedule",
        "s4bScheduleRun",
        "workspaceDrain",
        "engineSource",
    ] {
        let entry = kinds
            .iter()
            .find(|item| item.get("kind").and_then(Value::as_str) == Some(name))
            .ok_or_else(|| format!("missing {name}"))?;
        let retired = matches!(name, "wakeTimer" | "automationTimer");
        if entry.get("failing") != Some(&json!(0))
            || entry.get("retired") != Some(&json!(u32::from(retired)))
            || entry.get("oldestFirstFailedAtMillis")
                != Some(&json!(retired.then_some(1767225600000_i64)))
            || entry.get("lastFailure") != Some(&json!(retired.then_some("statementRejected")))
        {
            return Err(format!("wrong health {entry}").into());
        }
    }
    for (body, id, kind, next) in [
        (
            json!({"operation":"listRetired","limit":1}),
            FIRST,
            "wakeTimer",
            Some(FIRST),
        ),
        (
            json!({"operation":"listRetired","limit":1,"after":FIRST}),
            SECOND,
            "automationTimer",
            None,
        ),
    ] {
        client.expect(&body,json!({"result":"retired","items":[{"attemptId":id,"subjectKey":id,"kind":kind,"count":2,"retiredAtMillis":1767225600000_i64,"failureClass":"statementRejected","lastFailure":null}],"next":next})).await?;
    }
    host.execute(
        "UPDATE engine_work_attempts SET machine_kind='unknown_kind' WHERE attempt_id=?",
        &[SECOND],
    )
    .await?;
    client
        .expect(&json!({"operation":"listRetired","limit":10}),json!({"result":"retired","items":[{"attemptId":FIRST,"subjectKey":FIRST,"kind":"wakeTimer","count":2,"retiredAtMillis":1767225600000_i64,"failureClass":"statementRejected","lastFailure":null}],"next":null}))
        .await?;
    client.corrupt(json!({"operation":"health"})).await
}

pub async fn permission(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let owner = setup(host).await?;
    seed(host, FIRST, "wake_timer").await?;
    wake(host, FIRST, "active").await?;
    let member = Person::member(host.organization(), NOW_SECONDS)?;
    super::expect_http(host.post(super::REVISIONS,&json!({"kind":"person","organizationId":host.organization(),"personId":member.id,"subjectId":member.subject,"revision":1,"state":"active"})).await?,200,"member floor")?;
    for (person, gateway) in [(&member, false), (&owner, true)] {
        let mut client = Client {
            socket: connect(host, person, gateway).await?,
            org: host.organization(),
            serial: 20,
        };
        let before = snapshot(host).await?;
        for body in [
            json!({"operation":"health"}),
            json!({"operation":"listRetired","limit":1}),
            mutation("retry", FIRST, &fresh_request_id(NOW_SECONDS)?),
            mutation("discard", FIRST, &fresh_request_id(NOW_SECONDS)?),
        ] {
            client
                .expect(
                    &body,
                    json!({"result":"refused","reason":{"kind":"notPermitted"}}),
                )
                .await?;
        }
        if snapshot(host).await? != before {
            return Err("unauthorized repair changed storage".into());
        }
    }
    Ok(())
}

pub async fn step_up(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let mut owner = setup(host).await?;
    let mut fresh = Client::open(host, &owner).await?;
    owner.second_factor_at = Some(NOW_SECONDS - 3601);
    let mut stale = Client::open(host, &owner).await?;
    for (action, id, result) in [
        ("retry", FIRST, "retried"),
        ("discard", SECOND, "discarded"),
    ] {
        seed(host, id, "wake_timer").await?;
        if action == "discard" {
            wake(host, id, "active").await?;
        }
        let op = fresh_request_id(NOW_SECONDS)?;
        let body = mutation(action, id, &op);
        let before = snapshot(host).await?;
        stale.expect(&body,json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":3600}})).await?;
        if before != snapshot(host).await? {
            return Err("step-up refusal spent operation or changed attempt".into());
        }
        fresh.expect(&body, json!({"result":result})).await?;
        let after = snapshot(host).await?;
        if !after[0].is_empty()
            || after[1].len() != before[1].len() + 1
            || (action == "discard"
                && after[2].first().and_then(|row| row.get(1)) != Some(&json!("disabled")))
        {
            return Err(format!("missing {action} effects {after:?}").into());
        }
        stale.expect(&body, json!({"result":result})).await?;
        let opposite = if action == "retry" {
            "discard"
        } else {
            "retry"
        };
        fresh
            .expect(&mutation(opposite, id, &op), refused("conflict"))
            .await?;
        if after != snapshot(host).await? {
            return Err("replay or conflict changed state".into());
        }
    }
    Ok(())
}

fn refused(kind: &str) -> Value {
    json!({"result":"refused","reason":{"kind":kind}})
}

pub async fn refusals(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let owner = setup(host).await?;
    let mut client = Client::open(host, &owner).await?;
    seed(host, FIRST, "wake_timer").await?;
    seed(host, SECOND, "direct_message").await?;
    let stale = mutation("discard", FIRST, &fresh_request_id(NOW_SECONDS)?);
    client.expect(&stale, refused("stale")).await?;
    wake(host, FIRST, "broken").await?;
    client.expect(&stale, refused("stale")).await?;
    client
        .expect(
            &mutation("discard", FIRST, &fresh_request_id(NOW_SECONDS)?),
            refused("subjectUnreadable"),
        )
        .await?;
    client
        .expect(
            &mutation("discard", SECOND, &fresh_request_id(NOW_SECONDS)?),
            refused("discardUnsupported"),
        )
        .await?;
    client
        .expect(
            &mutation("retry", HIDDEN, &fresh_request_id(NOW_SECONDS)?),
            refused("notFound"),
        )
        .await?;
    host.execute("UPDATE engine_work_attempts SET state='failing',retired_at=NULL,next_try_at=last_failed_at WHERE attempt_id=?",&[SECOND]).await?;
    client
        .expect(
            &mutation("retry", SECOND, &fresh_request_id(NOW_SECONDS)?),
            refused("notRetired"),
        )
        .await?;
    if host.rows(RECEIPTS).await?.len() != 5 || host.rows(ATTEMPTS).await?.len() != 2 {
        return Err("refusal retention changed the wrong rows".into());
    }
    host.execute(
        "UPDATE runtime_request_log SET answer=? WHERE request_id=?",
        &[
            r#"{"result":"refused","reason":"requestReused"}"#,
            stale
                .get("operationId")
                .and_then(Value::as_str)
                .ok_or("missing operation")?,
        ],
    )
    .await?;
    client.corrupt(stale).await
}

pub async fn stale_floor(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let owner = setup(host).await?;
    seed(host, FIRST, "wake_timer").await?;
    wake(host, FIRST, "active").await?;
    let mut retry = Client::open(host, &owner).await?;
    let mut discard = Client::open(host, &owner).await?;
    for client in [&mut retry, &mut discard] {
        client.answer(json!({"operation":"health"})).await?;
    }
    let before = snapshot(host).await?;
    // Advance the persisted floor without the push so each next frame has to check it.
    host.execute(
        "UPDATE signin_person_authorization_floors SET minimum_revision=5 WHERE person_id=?",
        &[&owner.id],
    )
    .await?;
    for (mut client, action) in [(retry, "retry"), (discard, "discard")] {
        client
            .send(mutation(action, FIRST, &fresh_request_id(NOW_SECONDS)?))
            .await?;
        super::expect_reconnect(&mut client.socket, "repair after floor change").await?;
    }
    // The revision entry point also pushes a reconnect before a client can send again.
    let mut current = owner;
    current.revision = 5;
    let mut subscribed = Client::open(host, &current).await?;
    subscribed.answer(json!({"operation":"health"})).await?;
    super::expect_http(
        host.post(
            super::REVISIONS,
            &super::person_revision(host.organization(), 6),
        )
        .await?,
        200,
        "repair person revision",
    )?;
    super::expect_reconnect(&mut subscribed.socket, "pushed repair revision").await?;
    if before != snapshot(host).await? {
        return Err("stale floor changed storage".into());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RepairFault {
    AnswerLost,
    AlarmRolledBack,
    AlarmFailedAfterCommit,
}

pub async fn fault(
    host: &impl PersonLinkEdgeHost,
    fault: RepairFault,
    arm: impl AsyncFn(&str) -> Result<()>,
) -> Result<()> {
    let owner = setup(host).await?;
    for (action, id, result) in [
        ("retry", FIRST, "retried"),
        ("discard", SECOND, "discarded"),
    ] {
        let mut client = Client::open(host, &owner).await?;
        seed(host, id, "wake_timer").await?;
        if action == "discard" {
            wake(host, id, "active").await?;
        }
        let operation = fresh_request_id(NOW_SECONDS)?;
        let body = mutation(action, id, &operation);
        let before = snapshot(host).await?;
        arm(&operation).await?;
        if fault == RepairFault::AlarmFailedAfterCommit {
            client.expect(&body, json!({"result":result})).await?;
        } else {
            client.send(body.clone()).await?;
            let message = read(&mut client.socket, "repair fault").await?;
            if !matches!(message,Message::Close{code,..} if u16::from(code)==1011) {
                return Err(format!("expected unanswered {action}, got {message:?}").into());
            }
        }
        let observed = snapshot(host).await?;
        if fault == RepairFault::AlarmRolledBack {
            if before != observed {
                return Err("alarm failure left a partial commit".into());
            }
        } else if !observed[0].is_empty() || observed[1].len() != before[1].len() + 1 {
            return Err("fault missed the commit".into());
        }
        let mut again = Client::open(host, &owner).await?;
        again.expect(&body, json!({"result":result})).await?;
        let committed = snapshot(host).await?;
        if !committed[0].is_empty()
            || committed[1].len() != before[1].len() + 1
            || (action == "discard"
                && committed[2].first().and_then(|row| row.get(1)) != Some(&json!("disabled")))
            || (fault != RepairFault::AlarmRolledBack && observed != committed)
        {
            return Err(format!("wrong effects after {action} recovery: {committed:?}").into());
        }
        again.expect(&body, json!({"result":result})).await?;
        if committed != snapshot(host).await? {
            return Err("repeated recovery changed storage".into());
        }
    }
    Ok(())
}
