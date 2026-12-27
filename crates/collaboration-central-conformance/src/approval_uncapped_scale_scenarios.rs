//! Shared Proof 3 (measured run/session/enrollment end at 1,000, 5,000, and 100 x 1 MB)
//! and both-host `EXPLAIN QUERY PLAN` verification for Tokio and Cloudflare Durable Object.

use std::time::Instant;

use approval_request_protocol::{
    APPROVAL_OFFER_MAX_BYTES, Label, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, ProviderHolder, Raise, RaiseReply, RegisterRunReply, RegisterRunRequest,
    RouterRunId, ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, LinkRequest, RequestPayload,
    SessionRequestProof, TypedCallResult,
    approval_rpc::{ApprovalServiceTarget, RaiseApprovalRpc, RegisterRunRpc},
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use central_storage::{SafeInteger, SqlValue, Statement};
use fleet_identity_protocol::EndFleetSessionReply;
use fleet_rpc::Envelope;
use reqwest_websocket::CloseCode;
use serde_json::{Value, json};
use workspace_ids::SessionRef;
use workspace_model::Caller;

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        ApprovalLinkFixture, provider_ask, receive_frame, register_run, require_receipt, send_frame,
    },
    approval_seed::create_bound,
    approval_uncapped_scenarios::{
        pipeline_central_calls, publish_person_floors, request_id_for,
        session_end_live_link_delivers_all_once,
    },
    session_link_scenarios::{
        SESSION_WORKSPACE, answer as session_answer, call as session_call, end,
    },
    signin_fixtures::{
        Person, approval_socket::LIST, person_approval_races::PersonApprovalRaceFixture,
    },
};

fn one_mb_tool_raise(
    run: &RouterRunId,
    session: &workspace_ids::CentralSessionId,
    ordinal: u32,
) -> Result<Raise> {
    let base_tool = ToolRequestOffer::new(ToolRequestOfferFields {
        title: String::new(),
        tool: Some("run_command".to_owned()),
        kind: ToolKind::Execute,
        input: ToolInput::NotReported {},
        changes: Vec::new(),
        texts: Vec::new(),
        locations: Vec::new(),
        attachments: Vec::new(),
        options: OfferedOptions::new(vec![OfferedOption {
            id: OfferedOptionId::new(1)?,
            label: Label::new("Allow")?,
            effect: OptionEffect::Allow,
            lasts: OptionLifetime::ThisRequest {},
        }])?,
    })?;
    let pad = APPROVAL_OFFER_MAX_BYTES - serde_json::to_vec(&base_tool)?.len();
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "t".repeat(pad),
        ..base_tool.into_fields()
    })?;
    Ok(Raise::ToolRequest {
        request_id: request_id_for(0x5100, ordinal)?,
        holder: ProviderHolder {
            session_id: session.clone(),
            router_run: run.clone(),
        },
        offer,
    })
}

async fn count_sql(fixture: &impl ApprovalLinkFixture, sql: &'static str) -> Result<i64> {
    let outcome = fixture.read(Statement { sql, args: vec![] }).await?;
    match outcome.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(n)] => Ok(n.get()),
            other => Err(format!("expected integer count, got {other:?}").into()),
        },
        other => Err(format!("expected one count row, got {other:?}").into()),
    }
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn int(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(
        SafeInteger::new(value).map_err(|_| "safe integer")?,
    ))
}

/// Verifies `EXPLAIN QUERY PLAN` for all three paged settlement/recovery queries on the live
/// host's SQLite engine (Tokio SQLx or Cloudflare Durable Object SQLite).
pub async fn verify_paged_settlement_query_plans(
    fixture: &impl ApprovalLinkFixture,
    host_label: &str,
) -> Result<()> {
    let checks: [(&str, &'static str, Vec<SqlValue>, &str); 3] = [
        (
            "read_outstanding_approval_rows",
            "EXPLAIN QUERY PLAN \
             SELECT requests.*, provenance.origin_kind AS provenance_origin_kind, \
                    provenance.machine_id AS provenance_machine_id, \
                    provenance.workspace_id AS provenance_workspace_id, \
                    holder.workspace_id AS holder_workspace_id \
             FROM approval_lifecycle_requests AS requests \
             LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id \
             LEFT JOIN actor_machine_sessions AS holder ON holder.central_session_id = requests.holder_session_id \
             WHERE requests.organization_id = ?1 AND requests.machine_id = ?2 AND requests.enrollment_id = ?3 \
               AND router_run_id = ?4 \
               AND (record_state = 'waiting' OR (record_state = 'ended' AND delivery_state = 'owed')) \
               AND (record_state = 'waiting' OR (ended_at IS NULL OR (?5 IS NOT NULL AND ended_at > ?5))) \
             ORDER BY requests.approval_row_id \
             LIMIT ?6",
            vec![
                text("o"),
                text("m"),
                text("e"),
                text("r"),
                text("2026-11-20T00:00:00.000Z"),
                int(8)?,
            ],
            "USING INDEX approval_requests_outstanding",
        ),
        (
            "read_waiting_approval_session_rows",
            "EXPLAIN QUERY PLAN \
             SELECT requests.*, provenance.origin_kind AS provenance_origin_kind, \
                    provenance.machine_id AS provenance_machine_id, \
                    provenance.workspace_id AS provenance_workspace_id, \
                    holder.workspace_id AS holder_workspace_id \
             FROM approval_lifecycle_requests AS requests \
             LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id \
             LEFT JOIN actor_machine_sessions AS holder ON holder.central_session_id = requests.holder_session_id \
             WHERE requests.organization_id = ?1 AND requests.machine_id = ?2 AND requests.enrollment_id = ?3 \
               AND holder_session_id = ?4 AND record_state = 'waiting' \
             ORDER BY requests.approval_row_id \
             LIMIT ?5",
            vec![text("o"), text("m"), text("e"), text("s"), int(8)?],
            "USING INDEX approval_requests_waiting_session",
        ),
        (
            "read_recoverable_approval_rows",
            "EXPLAIN QUERY PLAN \
             SELECT requests.*, provenance.origin_kind AS provenance_origin_kind, \
                    provenance.machine_id AS provenance_machine_id, \
                    provenance.workspace_id AS provenance_workspace_id, \
                    holder.workspace_id AS holder_workspace_id \
             FROM approval_lifecycle_requests AS requests \
             LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id \
             LEFT JOIN actor_machine_sessions AS holder ON holder.central_session_id = requests.holder_session_id \
             WHERE requests.organization_id = ?1 AND requests.machine_id = ?2 AND requests.enrollment_id = ?3 \
               AND router_run_id = ?4 \
               AND requests.approval_row_id > ?7 \
               AND (record_state = 'waiting' OR (record_state = 'ended' AND delivery_state = 'owed')) \
               AND ((record_state = 'waiting' AND deadline_ms <= ?5) \
                    OR (record_state = 'ended' AND delivery_state = 'owed' \
                        AND (ended_at IS NULL OR (?6 IS NOT NULL AND ended_at > ?6)))) \
             ORDER BY requests.approval_row_id \
             LIMIT ?8",
            vec![
                text("o"),
                text("m"),
                text("e"),
                text("r"),
                int(1_795_000_000_000)?,
                text("2026-11-20T00:00:00.000Z"),
                text(""),
                int(8)?,
            ],
            "USING INDEX approval_requests_outstanding",
        ),
    ];

    for (name, sql, args, expected_index) in checks {
        let outcome = fixture.read(Statement { sql, args }).await?;
        let details: Vec<String> = outcome
            .rows
            .iter()
            .filter_map(|row| match row.get(3) {
                Some(SqlValue::Text(detail)) => Some(detail.clone()),
                _ => None,
            })
            .collect();
        println!("[{host_label}] EXPLAIN QUERY PLAN {name}: {details:?}");
        if !details.iter().any(|line| line.contains(expected_index)) {
            return Err(
                format!("[{host_label}] {name} did not use {expected_index}: {details:?}").into(),
            );
        }
        if details.iter().any(|line| line.contains("TEMP B-TREE")) {
            return Err(format!("[{host_label}] {name} used TEMP B-TREE: {details:?}").into());
        }
    }
    Ok(())
}

/// Proof 3: seed `count` open requests (small or ~1 MB) and measure ending the Router run.
pub async fn measure_run_end_scale(
    fixture: &impl ApprovalLinkFixture,
    host_label: &str,
    count: usize,
    large_1mb: bool,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 50, None).await?;

    let mut raises = Vec::with_capacity(count);
    for ordinal in 0..u32::try_from(count)? {
        if large_1mb {
            raises.push(one_mb_tool_raise(&target.router_run, &session, ordinal)?);
        } else {
            raises.push(provider_ask(
                &target.router_run,
                &session,
                u16::try_from(ordinal)?,
            )?);
        }
    }
    let tag = if large_1mb { 0x5200 } else { 0x5210 };
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, tag, raises).await?
    {
        require_receipt(reply)?;
    }
    socket.close(CloseCode::Normal, None).await?;

    let replacement: RouterRunId = "019f0000-0000-7000-8000-0000000054aa".parse()?;
    let mut replacement_socket = fixture.connect_without_capabilities().await?;
    let started = Instant::now();
    assert_eq!(
        register_run(&mut replacement_socket, organization, &replacement).await?,
        RegisterRunReply::Registered {}
    );
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    let kind = if large_1mb { "1MB" } else { "small" };
    println!("[{host_label}] PROOF3 run_end count={count} kind={kind} elapsed_ms={elapsed_ms:.2}");
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        i64::try_from(count)?
    );
    replacement_socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proof 3: seed `count` small open requests and measure ending the provider session.
pub async fn measure_session_end_scale(
    fixture: &impl ApprovalLinkFixture,
    host_label: &str,
    count: usize,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 51, None).await?;

    let mut raises = Vec::with_capacity(count);
    for ordinal in 0..u16::try_from(count)? {
        raises.push(provider_ask(&target.router_run, &session, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x5220, raises)
            .await?
    {
        require_receipt(reply)?;
    }

    let started = Instant::now();
    let ended = session_answer::<EndFleetSessionRpc>(
        session_call::<EndFleetSessionRpc>(&mut socket, organization, end(session.clone())).await?,
        organization,
    )?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert!(matches!(ended, EndFleetSessionReply::Settled { .. }));
    println!(
        "[{host_label}] PROOF3 session_end count={count} kind=small elapsed_ms={elapsed_ms:.2}"
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
        )
        .await?,
        i64::try_from(count)?
    );
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proof 3 (Change 1): measure ending a session with `count` open requests while the Mac link
/// has capabilities announced and receives every ending live.
pub async fn measure_session_end_scale_with_capabilities(
    fixture: &impl ApprovalLinkFixture,
    host_label: &str,
    count: usize,
) -> Result<()> {
    let (rpc_ms, drain_ms) = session_end_live_link_delivers_all_once(fixture, count).await?;
    println!(
        "[{host_label}] PROOF3 session_end_with_capabilities count={count} kind=small rpc_ms={rpc_ms:.2} drain_ms={drain_ms:.2}"
    );
    Ok(())
}

/// Proof 3: seed `count` small open requests and measure ending the enrollment.
pub async fn measure_enrollment_end_scale(
    fixture: &impl ApprovalLinkFixture,
    host_label: &str,
    count: usize,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 52, None).await?;

    let mut raises = Vec::with_capacity(count);
    for ordinal in 0..u16::try_from(count)? {
        raises.push(provider_ask(&target.router_run, &session, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x5230, raises)
            .await?
    {
        require_receipt(reply)?;
    }
    socket.close(CloseCode::Normal, None).await?;

    let started = Instant::now();
    fixture
        .end_enrollment_through_login(crate::approval_link_scenarios::EnrollmentLoginEnd::Revoke)
        .await?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    println!(
        "[{host_label}] PROOF3 enrollment_end count={count} kind=small elapsed_ms={elapsed_ms:.2}"
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        i64::try_from(count)?
    );
    Ok(())
}

/// Proof 3 (Advisor addition): measure how long three concurrent calls to the same
/// organization wait while a run with `count` (1,000 or 5,000) open requests ends:
/// 1) a person's list of approvals, 2) a direct message, 3) a new approval request.
pub async fn measure_run_end_with_concurrent_calls(
    fixture: &impl PersonApprovalRaceFixture,
    host_label: &str,
    count: usize,
) -> Result<()> {
    let link = fixture.link();
    let target = link.target()?;
    let organization = &target.organization_id;
    let mut socket = link.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, session_secret) = create_bound(&mut socket, organization, 55, None).await?;

    let mut raises = Vec::with_capacity(count);
    for ordinal in 0..u16::try_from(count)? {
        raises.push(provider_ask(&target.router_run, &session, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x5240, raises)
            .await?
    {
        require_receipt(reply)?;
    }
    socket.close(CloseCode::Normal, None).await?;

    // Prepare person socket joined to SESSION_WORKSPACE for the concurrent approval list.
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

    // Open replacement socket and send: RegisterRun(replacement), a direct message, and a new
    // Raise concurrently alongside the person's listPersonApprovals call.
    let replacement: RouterRunId = "019f0000-0000-7000-8000-0000000054bb".parse()?;
    let mut rep_socket = link.connect_without_capabilities().await?;
    let service_target = ApprovalServiceTarget {
        organization_id: organization.clone(),
    };
    let cid_retire: CorrelationId = "019f0000-0000-7000-8000-000000007701".parse()?;
    let cid_mail: CorrelationId = "019f0000-0000-7000-8000-000000007702".parse()?;
    let cid_raise: CorrelationId = "019f0000-0000-7000-8000-000000007703".parse()?;

    let now = chrono::DateTime::from_timestamp(link.now_seconds(), 0).ok_or("fixture clock")?;
    let mail_session_ref = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "approval-provider-55".parse()?,
    };
    let mail_request = LinkRequest::new(
        cid_mail.clone(),
        Caller::Session(mail_session_ref.clone()),
        RequestPayload::Mail(serde_json::from_value(json!({
            "requestId": "019f0000-0000-7000-8000-000000007704",
            "operation": {
                "kind": "sendMessage",
                "to": mail_session_ref,
                "body": "concurrent message during run retirement",
                "delivery": "auto",
                "replyTo": null,
                "sentAt": now,
            }
        }))?),
    )?
    .with_session_proof(SessionRequestProof {
        central_session_id: session.clone(),
        secret: session_secret,
    });
    let new_ask = provider_ask(&replacement, &session, 9_999)?;

    let org_for_person = organization.clone();
    let machine_future = async {
        let t_retire = Instant::now();
        send_frame(
            &mut rep_socket,
            LinkFrame::Data(DataFrame::CallCentral {
                correlation_id: cid_retire.clone(),
                request: Box::new(RegisterRunRpc::request(Envelope {
                    target: service_target.clone(),
                    body: RegisterRunRequest {
                        router_run: replacement.clone(),
                    },
                })),
            }),
        )
        .await?;
        let t_mail = Instant::now();
        send_frame(
            &mut rep_socket,
            LinkFrame::Data(DataFrame::Request {
                request: Box::new(mail_request),
            }),
        )
        .await?;
        let t_raise = Instant::now();
        send_frame(
            &mut rep_socket,
            LinkFrame::Data(DataFrame::CallCentral {
                correlation_id: cid_raise.clone(),
                request: Box::new(RaiseApprovalRpc::request(Envelope {
                    target: service_target.clone(),
                    body: new_ask,
                })),
            }),
        )
        .await?;

        let mut retire_ms = None;
        let mut mail_ms = None;
        let mut raise_ms = None;
        while retire_ms.is_none() || mail_ms.is_none() || raise_ms.is_none() {
            match receive_frame(&mut rep_socket).await? {
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id,
                    result,
                }) if correlation_id == cid_retire => {
                    retire_ms = Some(t_retire.elapsed().as_secs_f64() * 1_000.0);
                    let TypedCallResult::Answered { reply } = *result else {
                        return Err(format!("retire refused: {result:?}").into());
                    };
                    let envelope =
                        RegisterRunRpc::take_reply(reply).ok_or("unexpected retire reply type")?;
                    assert_eq!(envelope.body, RegisterRunReply::Registered {});
                }
                LinkFrame::Data(DataFrame::Reply { correlation_id, .. })
                    if correlation_id == cid_mail =>
                {
                    mail_ms = Some(t_mail.elapsed().as_secs_f64() * 1_000.0);
                }
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id,
                    result,
                }) if correlation_id == cid_raise => {
                    raise_ms = Some(t_raise.elapsed().as_secs_f64() * 1_000.0);
                    if let TypedCallResult::Answered { reply } = *result {
                        let envelope = RaiseApprovalRpc::take_reply(reply)
                            .ok_or("unexpected raise reply type")?;
                        assert!(matches!(
                            envelope.body,
                            RaiseReply::Receipt { .. } | RaiseReply::AuthorityRefused { .. }
                        ));
                    }
                }
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => {
                    return Err(
                        format!("unexpected frame during concurrent test: {other:?}").into(),
                    );
                }
            }
        }
        Ok::<(f64, f64, f64), Box<dyn std::error::Error + Send + Sync>>((
            retire_ms.ok_or("missing retire_ms")?,
            mail_ms.ok_or("missing mail_ms")?,
            raise_ms.ok_or("missing raise_ms")?,
        ))
    };

    let person_future = async {
        let t_list = Instant::now();
        let raw = person_socket
            .call(
                LIST,
                org_for_person.as_str(),
                &json!({"filter": "waiting", "cursor": null, "limit": 50}),
            )
            .await?
            .answer()?;
        let elapsed = t_list.elapsed().as_secs_f64() * 1_000.0;
        let page: Value = serde_json::from_slice(&raw)?;
        assert_eq!(page.get("kind").and_then(Value::as_str), Some("page"));
        Ok::<f64, Box<dyn std::error::Error + Send + Sync>>(elapsed)
    };

    let (machine_res, person_res) = tokio::join!(machine_future, person_future);
    let (retire_ms, mail_ms, raise_ms) = machine_res?;
    let person_list_ms = person_res?;
    let longest_wait_ms = person_list_ms.max(mail_ms).max(raise_ms);
    println!(
        "[{host_label}] PROOF3 concurrent_wait count={count} run_end_ms={retire_ms:.2} \
         person_list_ms={person_list_ms:.2} message_ms={mail_ms:.2} \
         new_approval_ms={raise_ms:.2} longest_wait_ms={longest_wait_ms:.2}"
    );
    assert_eq!(
        count_sql(
            link,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        i64::try_from(count)?
    );
    rep_socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
