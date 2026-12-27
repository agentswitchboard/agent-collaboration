//! Shared Proof 2 (1,000 open requests of one Router run, parent & person paging, decisions,
//! alarm timeouts, run replacement) plus re-exported Proofs 4 & 5 for both central hosts.

use std::collections::{BTreeMap, BTreeSet};

use approval_request_protocol::{
    Answer, ApprovalDestination, ApprovalRequestId, ApprovalSessionCall,
    DecideApprovalAsSessionReply, DecideApprovalAsSessionRequest, DeliverEndingReply, Ending,
    ListApprovalsForSessionReply, ListApprovalsForSessionRequest, OfferedOptionId,
    PassOnApprovalReply, PassOnApprovalRequest, RegisterRunReply, RouterRunId,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCallKind, TypedCallResult,
    approval_rpc::{
        ApprovalServiceTarget, DecideApprovalAsSessionRpc, ListApprovalsForSessionRpc,
        PassOnApprovalForSessionRpc, RaiseApprovalRpc,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, WebSocket};
use serde_json::{Value, json};
use workspace_ids::RequestId;

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        ApprovalLinkFixture, announce_mac_calls, answer_ending, next_ending, provider_ask,
        receive_frame, register_run, renew, require_receipt, seeded_allow, send_frame,
    },
    approval_seed::create_bound,
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        OWNER, OWNER_SUBJECT, POLICY, Person,
        approval_socket::{DECIDE, LIST},
        fresh_request_id,
        person_approval_races::PersonApprovalRaceFixture,
    },
};

#[path = "approval_authority_retry_scenario.rs"]
mod authority_retry;
#[path = "approval_uncapped_recovery_scenarios.rs"]
mod recovery;
pub use authority_retry::full_link_retries_authority_read_after_one_second;
pub use recovery::{
    killed_between_commit_and_answer_replays_same_end,
    reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss,
    session_end_1000_live_link_delivers_all_once, session_end_live_link_delivers_all_once,
};

const PIPELINE_BATCH: usize = 32;
const REVISIONS: &str = "/internal/organization-authorization-revisions";

fn correlation_id(tag: u16, seq: u32) -> Result<CorrelationId> {
    Ok(format!("019f0000-0000-7000-8000-{tag:04x}{seq:08x}").parse()?)
}

pub(crate) fn request_id_for(tag: u16, ordinal: u32) -> Result<ApprovalRequestId> {
    Ok(format!("019f0000-0000-7000-8000-{tag:04x}{ordinal:08x}").parse()?)
}

pub(super) fn operation_id_for(tag: u16, ordinal: u32) -> Result<RequestId> {
    Ok(format!("019f0000-0000-7000-8000-{tag:04x}{ordinal:08x}").parse()?)
}

/// Sends `requests` in pipelined batches of 32 (below `MAX_PENDING_TYPED_CALLS = 64`),
/// returning each reply matched to its exact correlation ID in the original order.
pub(crate) async fn pipeline_central_calls<R: CentralLinkRpc<Target = ApprovalServiceTarget>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    tag: u16,
    requests: Vec<R::Request>,
) -> Result<Vec<R::Reply>> {
    let target = ApprovalServiceTarget {
        organization_id: organization.clone(),
    };
    let mut replies = Vec::with_capacity(requests.len());
    let mut seq = 1_u32;
    let mut iter = requests.into_iter().peekable();
    while iter.peek().is_some() {
        let mut batch_order = Vec::with_capacity(PIPELINE_BATCH);
        for _ in 0..PIPELINE_BATCH {
            let Some(body) = iter.next() else {
                break;
            };
            let cid = correlation_id(tag, seq)?;
            seq += 1;
            send_frame(
                socket,
                LinkFrame::Data(DataFrame::CallCentral {
                    correlation_id: cid.clone(),
                    request: Box::new(R::request(Envelope {
                        target: target.clone(),
                        body,
                    })),
                }),
            )
            .await?;
            batch_order.push(cid);
        }
        let mut received = BTreeMap::new();
        while received.len() < batch_order.len() {
            let frame = receive_frame(socket).await?;
            let LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result,
            }) = frame
            else {
                return Err(format!("expected CentralCallReply in pipeline, got {frame:?}").into());
            };
            let reply = match *result {
                TypedCallResult::Answered { reply } => {
                    R::take_reply(reply)
                        .filter(|envelope| envelope.target == target)
                        .ok_or("pipeline reply marker or target mismatch")?
                        .body
                }
                TypedCallResult::Refused { reason } => {
                    return Err(format!("pipeline call refused: {reason:?}").into());
                }
            };
            received.insert(correlation_id, reply);
        }
        for cid in batch_order {
            replies.push(
                received
                    .remove(&cid)
                    .ok_or("missing correlated pipeline reply")?,
            );
        }
    }
    Ok(replies)
}

pub(super) async fn connect_deliver_ending_only(
    fixture: &impl ApprovalLinkFixture,
) -> Result<WebSocket> {
    let mut socket = fixture.connect_without_capabilities().await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding]).await?;
    Ok(socket)
}

pub(super) async fn count_sql(
    fixture: &impl ApprovalLinkFixture,
    sql: &'static str,
) -> Result<i64> {
    let outcome = fixture.read(Statement { sql, args: vec![] }).await?;
    match outcome.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(n)] => Ok(n.get()),
            other => Err(format!("expected integer count, got {other:?}").into()),
        },
        other => Err(format!("expected one count row, got {other:?}").into()),
    }
}

pub(crate) async fn publish_person_floors(
    fixture: &impl PersonApprovalRaceFixture,
    organization: &str,
) -> Result<()> {
    for floor in [
        json!({
            "kind": "organization", "organizationId": organization, "revision": 3,
            "state": "active", "permissionPolicyDigest": POLICY,
        }),
        json!({
            "kind": "person", "organizationId": organization, "personId": OWNER,
            "subjectId": OWNER_SUBJECT, "revision": 4, "state": "active",
        }),
    ] {
        let (status, body) = fixture.post_private(REVISIONS, &floor, Vec::new()).await?;
        if status != 200 {
            return Err(format!(
                "expected HTTP 200 for floor, got {status}: {}",
                String::from_utf8_lossy(&body)
            )
            .into());
        }
    }
    Ok(())
}

/// Proof 2: 1,000 open requests of one Router run across parent & people routes;
/// parent and person both page through every visible request; some answered, some passed on,
/// some timed out by alarm, the rest open then settled cleanly on run replacement.
pub async fn uncapped_1000_open_requests_lifecycle_and_paging(
    fixture: &impl PersonApprovalRaceFixture,
) -> Result<()> {
    let link = fixture.link();
    let remaining = u64::try_from((-link.now_seconds()).rem_euclid(300))?;
    if remaining != 0 {
        link.advance(remaining).await?;
    }
    let target = link.target()?;
    let organization = &target.organization_id;
    let mut socket = connect_deliver_ending_only(link).await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );

    let (parent_id, parent_secret) = create_bound(&mut socket, organization, 10, None).await?;
    let (child_id, _) = create_bound(
        &mut socket,
        organization,
        11,
        Some((&parent_id, parent_secret.clone())),
    )
    .await?;
    let (ordinary_id, _) = create_bound(&mut socket, organization, 12, None).await?;

    // 20 requests at t=0 from ordinary session (deadline = t+3600, will time out by alarm).
    let mut timeout_ids = BTreeSet::new();
    let mut initial_raises = Vec::with_capacity(20);
    for ordinal in 0..20_u16 {
        let ask = provider_ask(&target.router_run, &ordinary_id, ordinal)?;
        timeout_ids.insert(ask.request_id().clone());
        initial_raises.push(ask);
    }
    let initial_replies = pipeline_central_calls::<RaiseApprovalRpc>(
        &mut socket,
        organization,
        0x1001,
        initial_raises,
    )
    .await?;
    let mut first_deadline = None;
    for reply in initial_replies {
        let receipt = require_receipt(reply)?;
        first_deadline.get_or_insert(receipt.window.deadline().timestamp());
    }
    let alarm_deadline = first_deadline.ok_or("missing first deadline")?;

    // Advance 60s so the next 980 requests expire later than the first 20.
    link.advance(60).await?;

    // 500 delegated requests (20..520) from child -> routed to parent.
    let mut parent_ids = BTreeSet::new();
    let mut child_raises = Vec::with_capacity(500);
    for ordinal in 20..520_u16 {
        let ask = provider_ask(&target.router_run, &child_id, ordinal)?;
        parent_ids.insert(ask.request_id().clone());
        child_raises.push(ask);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x1002, child_raises)
            .await?
    {
        require_receipt(reply)?;
    }

    // 480 direct people requests (520..1000) from ordinary -> routed to people.
    let mut direct_people_ids = BTreeSet::new();
    let mut ordinary_raises = Vec::with_capacity(480);
    for ordinal in 520..1000_u16 {
        let ask = provider_ask(&target.router_run, &ordinary_id, ordinal)?;
        direct_people_ids.insert(ask.request_id().clone());
        ordinary_raises.push(ask);
    }
    for reply in pipeline_central_calls::<RaiseApprovalRpc>(
        &mut socket,
        organization,
        0x1003,
        ordinary_raises,
    )
    .await?
    {
        require_receipt(reply)?;
    }
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        1_000
    );

    // Parent lists all 500 delegated requests page by page (100/page -> 5 pages).
    let mut seen_by_parent = BTreeSet::new();
    let mut parent_cursor = None;
    let mut parent_pages = 0_usize;
    loop {
        let replies = pipeline_central_calls::<ListApprovalsForSessionRpc>(
            &mut socket,
            organization,
            0x1010 + u16::try_from(parent_pages)?,
            vec![ApprovalSessionCall {
                session_id: parent_id.clone(),
                secret: parent_secret.clone(),
                input: ListApprovalsForSessionRequest {
                    cursor: parent_cursor,
                },
            }],
        )
        .await?;
        let [ListApprovalsForSessionReply::Page { items, next }] = replies.as_slice() else {
            return Err(format!("unexpected parent list reply: {replies:?}").into());
        };
        parent_pages += 1;
        for item in items {
            assert!(
                seen_by_parent.insert(item.request_id.clone()),
                "duplicate request in parent paging"
            );
        }
        parent_cursor = next.clone();
        if parent_cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen_by_parent, parent_ids);
    assert!(parent_pages >= 5);

    // Parent passes on 20 requests (20..40) to People.
    let mut passed_on_ids = BTreeSet::new();
    let mut pass_calls = Vec::with_capacity(20);
    for ordinal in 20..40_u16 {
        let req_id = provider_ask(&target.router_run, &child_id, ordinal)?
            .request_id()
            .clone();
        passed_on_ids.insert(req_id.clone());
        pass_calls.push(ApprovalSessionCall {
            session_id: parent_id.clone(),
            secret: parent_secret.clone(),
            input: PassOnApprovalRequest {
                request_id: req_id,
                operation_id: operation_id_for(0x2001, u32::from(ordinal))?,
            },
        });
    }
    for reply in pipeline_central_calls::<PassOnApprovalForSessionRpc>(
        &mut socket,
        organization,
        0x1020,
        pass_calls,
    )
    .await?
    {
        assert_eq!(
            reply,
            PassOnApprovalReply::PassedOn {
                to: ApprovalDestination::People {}
            }
        );
    }

    // Person joins workspace and pages through all 520 people-visible requests (20 + 20 + 480).
    publish_person_floors(fixture, organization.as_str()).await?;
    fixture
        .connect_person(&Person::witnessing_owner(
            organization.as_str(),
            link.now_seconds(),
        )?)
        .await?
        .join_as_owner(organization.as_str(), SESSION_WORKSPACE)
        .await?;
    let mut person_socket = fixture
        .connect_person(&Person::owner(organization.as_str(), link.now_seconds())?)
        .await?;
    let mut seen_by_person = BTreeSet::new();
    let mut person_cursor: Option<String> = None;
    let mut person_pages = 0_usize;
    loop {
        let body = json!({
            "filter": "waiting",
            "cursor": person_cursor,
            "limit": 100,
        });
        let raw = person_socket
            .call(LIST, organization.as_str(), &body)
            .await?
            .answer()?;
        let page: Value = serde_json::from_slice(&raw)?;
        assert_eq!(page.get("kind").and_then(Value::as_str), Some("page"));
        person_pages += 1;
        let items = page
            .get("items")
            .and_then(Value::as_array)
            .ok_or("missing person page items")?;
        for item in items {
            let id: ApprovalRequestId = item
                .get("requestId")
                .and_then(Value::as_str)
                .ok_or("missing requestId on person page item")?
                .parse()?;
            assert!(
                seen_by_person.insert(id),
                "duplicate request in person paging"
            );
        }
        person_cursor = page
            .get("next")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if person_cursor.is_none() {
            break;
        }
    }
    let mut expected_people = BTreeSet::new();
    expected_people.extend(timeout_ids.iter().cloned());
    expected_people.extend(passed_on_ids.iter().cloned());
    expected_people.extend(direct_people_ids.iter().cloned());
    assert_eq!(seen_by_person, expected_people);
    assert!(person_pages >= 6);

    // Parent decides 10 requests (40..50); Person decides 10 requests (520..530).
    let mut decided_ids = BTreeSet::new();
    for ordinal in 40..50_u16 {
        let req_id = provider_ask(&target.router_run, &child_id, ordinal)?
            .request_id()
            .clone();
        let replies = pipeline_central_calls::<DecideApprovalAsSessionRpc>(
            &mut socket,
            organization,
            0x1030 + ordinal,
            vec![ApprovalSessionCall {
                session_id: parent_id.clone(),
                secret: parent_secret.clone(),
                input: DecideApprovalAsSessionRequest {
                    request_id: req_id.clone(),
                    operation_id: operation_id_for(0x2002, u32::from(ordinal))?,
                    value: Answer::Approval {
                        option_id: OfferedOptionId::new(1)?,
                    },
                },
            }],
        )
        .await?;
        assert!(matches!(
            replies.as_slice(),
            [DecideApprovalAsSessionReply::SavedDecision { .. }]
        ));
        let (cid, offered) = next_ending(&mut socket, &target).await?;
        assert_eq!(offered.request_id(), &req_id);
        assert!(matches!(offered.into_ending(), Ending::Decided { .. }));
        answer_ending(
            &mut socket,
            target.clone(),
            cid,
            DeliverEndingReply::Received {},
        )
        .await?;
        decided_ids.insert(req_id);
    }

    let allow_value = serde_json::to_value(seeded_allow()?)?;
    for ordinal in 520..530_u16 {
        let req_id = provider_ask(&target.router_run, &ordinary_id, ordinal)?
            .request_id()
            .clone();
        let body = json!({
            "requestId": req_id,
            "operationId": fresh_request_id(link.now_seconds())?,
            "answer": allow_value,
        });
        let raw = person_socket
            .call(DECIDE, organization.as_str(), &body)
            .await?
            .answer()?;
        let reply: Value = serde_json::from_slice(&raw)?;
        assert_eq!(
            reply.get("kind").and_then(Value::as_str),
            Some("savedDecision")
        );
        let (cid, offered) = next_ending(&mut socket, &target).await?;
        assert_eq!(offered.request_id(), &req_id);
        assert!(matches!(offered.into_ending(), Ending::Decided { .. }));
        answer_ending(
            &mut socket,
            target.clone(),
            cid,
            DeliverEndingReply::Received {},
        )
        .await?;
        decided_ids.insert(req_id);
    }
    assert_eq!(decided_ids.len(), 20);

    // Wait for all 20 Received replies to commit before advancing the fixture clock past the
    // 5-second Mac-call reply timeout.
    for _ in 0..2048 {
        if count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'",
        )
        .await?
            == 20
        {
            break;
        }
        tokio::task::yield_now().await;
    }

    // Advance to the first 20 requests' deadline, renewing token along the way, and fire alarm.
    while link.now_seconds() + 500 < alarm_deadline {
        link.advance(500).await?;
        renew(&mut socket, link.refresh().await?).await?;
    }
    let step = u64::try_from(alarm_deadline - link.now_seconds())?;
    if step > 0 {
        link.advance(step).await?;
    }
    link.observe_due_alarm().await?;

    let mut timed_out_seen = BTreeSet::new();
    for _ in 0..20 {
        let (cid, offered) = next_ending(&mut socket, &target).await?;
        assert_eq!(offered.clone().into_ending(), Ending::TimedOut {});
        assert!(timed_out_seen.insert(offered.request_id().clone()));
        answer_ending(
            &mut socket,
            target.clone(),
            cid,
            DeliverEndingReply::Received {},
        )
        .await?;
    }
    assert_eq!(timed_out_seen, timeout_ids);

    // Wait for all 40 Received answers to settle, leaving 960 still open.
    for _ in 0..2048 {
        if count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'",
        )
        .await?
            == 40
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        960
    );
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
        )
        .await?,
        40
    );

    // Retire the run via replacement: all 960 remaining open requests close cleanly while the
    // 40 already-delivered endings stay intact.
    socket.close(CloseCode::Normal, None).await?;
    let mut replacement_socket = link.connect_without_capabilities().await?;
    let replacement: RouterRunId = "019f0000-0000-7000-8000-000000005499".parse()?;
    assert_eq!(
        register_run(&mut replacement_socket, organization, &replacement).await?,
        RegisterRunReply::Registered {}
    );
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        960
    );
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
        )
        .await?,
        40
    );
    replacement_socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
