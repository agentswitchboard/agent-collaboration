//! R40/V32 on the hibernating Worker socket: a RenewMachineToken renews the open
//! connection, its rewritten attachment survives eviction, and a refusal keeps
//! the old expiry.
use super::fixture::{self, Fixture, MACHINE_ID, ORGANIZATION};
use super::{baseline, create_area};
use central_link_protocol::RequestPayload;
use central_link_protocol::{DataFrame, TokenRenewalRefusal, TokenRenewalResult};
use collaboration_central_conformance::fixture_link_reader::read_fixture_frame;
use collaboration_central_conformance::{ConformanceResult as Result, signin_fixtures as signed};
use reqwest_websocket::Message;
use runtime_primitives::Clock;
use std::time::Duration;
use workspace_model::{WorkspaceId, WorkspaceOperation, WorkspaceRequest, WorkspaceResult};

pub(super) fn renew(correlation: &str, token: &str) -> Result<DataFrame> {
    Ok(DataFrame::RenewMachineToken {
        correlation_id: correlation.parse()?,
        token: token.to_owned().try_into()?,
    })
}

pub(super) async fn renewal(
    link: &mut super::ConnectedLink,
    frame: DataFrame,
) -> Result<TokenRenewalResult> {
    let DataFrame::RenewMachineToken {
        correlation_id: sent,
        ..
    } = &frame
    else {
        return Err("renewal() sends a RenewMachineToken".into());
    };
    let sent = sent.clone();
    fixture::send(&mut link.socket, &frame).await?;
    match fixture::receive(&mut link.socket).await? {
        DataFrame::MachineTokenRenewal {
            correlation_id,
            result,
        } if correlation_id == sent => Ok(result),
        other => Err(format!("expected a renewal answer, got {other:?}").into()),
    }
}

#[tokio::test]
async fn renewal_on_the_open_socket_survives_eviction_and_runs_past_the_first_token() -> Result<()>
{
    let fixture = Fixture::new().await?;
    let result = renewal_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn renewal_journey(fixture: &Fixture) -> Result<()> {
    // Arrange: the open socket's first token counts for 600 s.
    let (mut link, _, workspace, _, _) = baseline(fixture).await?;

    // A token that fails verification is refused; the socket keeps its expiry.
    let rejected = renewal(
        &mut link,
        renew("019f0000-0000-7000-8000-00000000c301", "not.a.token")?,
    )
    .await?;
    if rejected
        != (TokenRenewalResult::Refused {
            reason: TokenRenewalRefusal::TokenRejected,
        })
    {
        return Err(format!("a rejected token must be refused: {rejected:?}").into());
    }

    // Act: at 300 s the Router renews on the open socket with a fresh token
    // whose grant runs to 900 s.
    fixture.clock.advance(Duration::from_secs(300))?;
    fixture
        .host
        .set_external_time_ms(fixture.clock.now().unix_millis())
        .await?;
    let _: bool = fixture
        .runtime()
        .control("clock", &fixture.clock.now().unix_millis())
        .await
        .unwrap();
    let token = signed::machine_token(
        ORGANIZATION,
        MACHINE_ID,
        fixture.enrollment.as_str(),
        signed::NOW_SECONDS + 300,
        signed::NOW_SECONDS + 900,
    )?;
    let renewed = renewal(
        &mut link,
        renew("019f0000-0000-7000-8000-00000000c302", &token)?,
    )
    .await?;
    let expected =
        chrono::DateTime::from_timestamp(signed::NOW_SECONDS + 900, 0).ok_or("renewed expiry")?;
    if renewed
        != (TokenRenewalResult::Renewed {
            effective_expires_at: expected,
            central_time: chrono::DateTime::from_timestamp_millis(
                fixture.clock.now().unix_millis(),
            )
            .ok_or("renewal clock")?,
        })
    {
        return Err(format!("the fresh token must renew the socket: {renewed:?}").into());
    }

    // Assert: after eviction, past the first token's 600 s, the restored socket
    // still admits a write; the renewed expiry came back from the attachment.
    fixture.host.c2_evict(&fixture.organization).await?;
    fixture.clock.advance(Duration::from_secs(400))?;
    fixture
        .host
        .set_external_time_ms(fixture.clock.now().unix_millis())
        .await?;
    let _: bool = fixture
        .runtime()
        .control("clock", &fixture.clock.now().unix_millis())
        .await
        .unwrap();
    let exchange = link
        .call_as(fixture::session_caller()?, create_area(&workspace)?)
        .await?;
    let admitted = matches!(
        &exchange.reply,
        DataFrame::Reply { result, .. } if matches!(
            result.as_ref(),
            central_link_protocol::ReplyPayload::Workspace(reply)
                if matches!(reply.result, workspace_model::WorkspaceResult::Done(_))
        )
    );
    if !admitted {
        return Err(format!(
            "the renewed socket must admit the write: {:?}",
            exchange.reply
        )
        .into());
    }
    drop(link);
    Ok(())
}

const OTHER_INSTALLATION: &str = "019f0000-0000-7000-8000-00000000cf2a";
const OTHER_ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000cf2b";

/// Moves the one injected clock and hands the time to the Worker and its object.
pub(super) async fn advance(fixture: &Fixture, seconds: u64) -> Result<()> {
    advance_time(fixture, Duration::from_secs(seconds)).await
}

pub(super) async fn advance_time(fixture: &Fixture, elapsed: Duration) -> Result<()> {
    fixture.clock.advance(elapsed)?;
    fixture
        .host
        .set_external_time_ms(fixture.clock.now().unix_millis())
        .await?;
    let _: bool = fixture
        .runtime()
        .control("clock", &fixture.clock.now().unix_millis())
        .await
        .unwrap();
    Ok(())
}

/// A fresh token for the fixture's enrollment, decided at `now` with a grant to `until`.
pub(super) fn fresh(fixture: &Fixture, now: i64, until: i64) -> Result<String> {
    signed::machine_token(
        ORGANIZATION,
        MACHINE_ID,
        fixture.enrollment.as_str(),
        signed::NOW_SECONDS + now,
        signed::NOW_SECONDS + until,
    )
}

fn retryable_expiry() -> TokenRenewalResult {
    TokenRenewalResult::Refused {
        reason: TokenRenewalRefusal::CentralUnavailable,
    }
}

async fn expect_expired_close(link: &mut super::ConnectedLink) -> Result<()> {
    let close = read_fixture_frame(&mut link.socket, "link close").await?;
    if !matches!(close, Some(Ok(Message::Close { code, .. }))
        if central_link_protocol::MachineLinkCloseCode::from_code(code.into()) ==
            Some(central_link_protocol::MachineLinkCloseCode::Expired))
    {
        return Err(format!("expected the old transport deadline close: {close:?}").into());
    }
    Ok(())
}

fn connection_enrollment_ended() -> TokenRenewalResult {
    TokenRenewalResult::Refused {
        reason: TokenRenewalRefusal::ConnectionEnrollmentEnded,
    }
}

fn area(request_id: &str, name: &str, workspace: &WorkspaceId) -> Result<WorkspaceRequest> {
    Ok(WorkspaceRequest {
        request_id: Some(request_id.parse()?),
        workspace_id: Some(workspace.clone()),
        operation: WorkspaceOperation::CreateArea {
            name: name.to_owned().try_into()?,
            description: "Test description".to_owned().try_into()?,
        },
    })
}

fn is_done(frame: &DataFrame) -> bool {
    matches!(
        frame,
        DataFrame::Reply { result, .. } if matches!(
            result.as_ref(),
            central_link_protocol::ReplyPayload::Workspace(reply)
                if matches!(reply.result, workspace_model::WorkspaceResult::Done(_))
        )
    )
}

#[tokio::test]
async fn a_renewal_at_the_live_deadline_answers_retryably_then_closes() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = deadline_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn deadline_journey(fixture: &Fixture) -> Result<()> {
    // Arrange: the open socket counts until +600.
    let (mut link, _, _, _, _) = baseline(fixture).await?;

    // Act: one second before the deadline a fresh token renews to +1199; at
    // the renewed deadline and after it, a still-valid fresh token is refused.
    advance(fixture, 599).await?;
    let just_before = renewal(
        &mut link,
        renew(
            "019f0000-0000-7000-8000-00000000c311",
            &fresh(fixture, 599, 1199)?,
        )?,
    )
    .await?;
    advance(fixture, 600).await?;
    let late = fresh(fixture, 1199, 1799)?;
    let at_deadline = renewal(
        &mut link,
        renew("019f0000-0000-7000-8000-00000000c312", &late)?,
    )
    .await?;
    // Assert
    let renewed_to =
        chrono::DateTime::from_timestamp(signed::NOW_SECONDS + 1199, 0).ok_or("renewed expiry")?;
    if just_before
        != (TokenRenewalResult::Renewed {
            effective_expires_at: renewed_to,
            central_time: chrono::DateTime::from_timestamp(signed::NOW_SECONDS + 599, 0)
                .ok_or("renewal clock")?,
        })
    {
        return Err(format!("one second before the deadline must renew: {just_before:?}").into());
    }
    if at_deadline != retryable_expiry() {
        return Err(format!("expected retryable expiry: {at_deadline:?}").into());
    }
    expect_expired_close(&mut link).await?;
    drop(link);
    Ok(())
}

#[tokio::test]
async fn every_refused_renewal_keeps_the_deadline_through_eviction() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = refusals_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn refusals_journey(fixture: &Fixture) -> Result<()> {
    // Arrange: the open socket counts until +600.
    let (mut link, _, workspace, _, _) = baseline(fixture).await?;
    let DataFrame::Welcome {
        effective_expires_at,
        ..
    } = &link.welcome
    else {
        return Err("expected the initial Welcome deadline".into());
    };
    let initial_lifetime = u64::try_from(effective_expires_at.timestamp() - signed::NOW_SECONDS)?;
    if initial_lifetime != 600 {
        return Err("Welcome must advertise the original grant deadline".into());
    }
    let other_machine = signed::machine_token(
        ORGANIZATION,
        OTHER_INSTALLATION,
        fixture.enrollment.as_str(),
        signed::NOW_SECONDS,
        signed::NOW_SECONDS + 900,
    )?;
    let other_enrollment = signed::machine_token(
        ORGANIZATION,
        MACHINE_ID,
        OTHER_ENROLLMENT,
        signed::NOW_SECONDS,
        signed::NOW_SECONDS + 900,
    )?;
    let wrong_client = signed::resign_machine_token(
        &fixture.token,
        &[
            ("client_id", serde_json::json!(OTHER_ENROLLMENT)),
            ("azp", serde_json::json!(OTHER_ENROLLMENT)),
        ],
    )?;
    let overlong = signed::resign_machine_token(
        &fixture.token,
        &[("exp", serde_json::json!(signed::NOW_SECONDS + 601))],
    )?;

    // Act: refusals without a successful renewal; then the object is evicted.
    let mut answers = Vec::new();
    for (correlation, token) in [
        ("019f0000-0000-7000-8000-00000000c321", "not.a.token"),
        (
            "019f0000-0000-7000-8000-00000000c322",
            other_machine.as_str(),
        ),
        (
            "019f0000-0000-7000-8000-00000000c323",
            other_enrollment.as_str(),
        ),
        (
            "019f0000-0000-7000-8000-00000000c325",
            wrong_client.as_str(),
        ),
        ("019f0000-0000-7000-8000-00000000c326", overlong.as_str()),
    ] {
        answers.push(renewal(&mut link, renew(correlation, token)?).await?);
    }
    // Hold the verified token before its applying sample under the org turn.
    let runtime = fixture.runtime();
    let pause = "beforeRenewalApplyingSample";
    if !runtime.control::<bool>("hold-central", &pause).await? {
        return Err("could not arm the renewal applying pause".into());
    }
    let correlation_id: central_link_protocol::CorrelationId =
        "019f0000-0000-7000-8000-00000000c327".parse()?;
    fixture::send(
        &mut link.socket,
        &DataFrame::RenewMachineToken {
            correlation_id: correlation_id.clone(),
            token: fresh(fixture, 0, 60)?.try_into()?,
        },
    )
    .await?;
    tokio::select! {
        arrived = runtime.control::<bool>("until-held-central", &pause) => {
            if !arrived? {
                return Err("verified renewal did not reach the applying pause".into());
            }
        }
        early = read_fixture_frame(&mut link.socket, "renewal link frame")=> {
            return Err(format!("renewal settled before its applying sample: {early:?}").into());
        }
    }
    advance(fixture, 60).await?;
    if !runtime.control::<bool>("release-central", &pause).await? {
        return Err("could not release the renewal applying pause".into());
    }
    match fixture::receive(&mut link.socket).await? {
        DataFrame::MachineTokenRenewal {
            correlation_id: received,
            result,
        } if received == correlation_id
            && serde_json::to_value(&result)?
                == serde_json::json!({"kind":"refused","reason":"presentedTokenExpired"}) => {}
        other => {
            return Err(format!("expected correlated presentedTokenExpired: {other:?}").into());
        }
    }

    fixture.host.c2_evict(&fixture.organization).await?;
    // The restored attachment still carries +600: a write at +599 lands, and
    // at +600 even a valid fresh token cannot renew it.
    advance(fixture, initial_lifetime - 60 - 1).await?;
    let before = link
        .call_as(
            fixture::session_caller()?,
            area(
                "019f0000-0000-7000-8000-00000000cf31",
                "Before the deadline",
                &workspace,
            )?,
        )
        .await?;
    advance(fixture, 1).await?;
    let at_deadline = renewal(
        &mut link,
        renew(
            "019f0000-0000-7000-8000-00000000c324",
            &fresh(fixture, 600, 1200)?,
        )?,
    )
    .await?;

    // Assert
    let expected = [
        TokenRenewalRefusal::TokenRejected,
        TokenRenewalRefusal::DifferentMachine,
        TokenRenewalRefusal::DifferentEnrollment,
        TokenRenewalRefusal::TokenRejected,
        TokenRenewalRefusal::TokenRejected,
    ]
    .map(|reason| TokenRenewalResult::Refused { reason });
    if answers != expected {
        return Err(format!("each refusal carries its reason: {answers:?}").into());
    }
    if !is_done(&before.reply) {
        return Err(format!("the old deadline still admits +599: {:?}", before.reply).into());
    }
    if at_deadline != retryable_expiry() {
        return Err(format!("expected retryable expiry: {at_deadline:?}").into());
    }
    expect_expired_close(&mut link).await?;
    drop(link);
    Ok(())
}

#[tokio::test]
async fn a_renewal_after_the_enrollment_is_superseded_is_refused_as_connection_enrollment_ended()
-> Result<()> {
    let fixture = Fixture::new().await?;
    let result = superseded_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn superseded_journey(fixture: &Fixture) -> Result<()> {
    let (mut link, _, _, _, _) = baseline(fixture).await?;
    let token = fresh(fixture, 0, 900)?;
    // Restore from a committed terminal row with no immediate host signal.
    fixture.runtime().run_batch(central_storage::StatementBatch {
        statements: vec![
            central_storage::GuardedStatement {
                statement: central_storage::Statement {
                    sql: "UPDATE login_machine_approvals SET state='ended',end_reason='superseded',last_grant_at=NULL,ended_at=updated_at WHERE approval_id=?",
                    args: vec![central_storage::SqlValue::Text(fixture.enrollment.as_str().to_owned())],
                },
                expect: central_storage::RowExpectation::Exactly(1),
            },
            central_storage::GuardedStatement {
                statement: central_storage::Statement {
                    sql: "UPDATE login_machines SET state='revoked',enrollment_generation=enrollment_generation+1 WHERE machine_id=?",
                    args: vec![central_storage::SqlValue::Text(MACHINE_ID.to_owned())],
                },
                expect: central_storage::RowExpectation::Exactly(1),
            },
        ],
        alarm: central_storage::AlarmUpdate::Unchanged,
    }).await?;
    advance(fixture, 600).await?;
    let answer = renewal(
        &mut link,
        renew("019f0000-0000-7000-8000-00000000c331", &token)?,
    )
    .await?;
    if answer != connection_enrollment_ended() {
        return Err(format!("a stored ending wins over the old deadline: {answer:?}").into());
    }
    let close = read_fixture_frame(&mut link.socket, "link close").await?;
    if !matches!(close, Some(Ok(Message::Close { code, .. }))
        if central_link_protocol::MachineLinkCloseCode::from_code(code.into()) ==
            Some(central_link_protocol::MachineLinkCloseCode::Inactive))
    {
        return Err(format!("expected the terminal enrollment close: {close:?}").into());
    }
    Ok(())
}

#[tokio::test]
async fn a_batch_after_the_deadline_refuses_every_member_and_then_closes() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = lapsed_batch_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn lapsed_batch_journey(fixture: &Fixture) -> Result<()> {
    let (mut link, _, workspace, _, _) = baseline(fixture).await?;
    advance(fixture, 600).await?;

    // The batch helper checks each reply's correlation and order.
    let (_, replies) = link
        .batch(vec![
            RequestPayload::Workspace(area(
                "019f0000-0000-7000-8000-00000000cf41",
                "Lapsed member A",
                &workspace,
            )?),
            RequestPayload::Workspace(area(
                "019f0000-0000-7000-8000-00000000cf42",
                "Lapsed member B",
                &workspace,
            )?),
        ])
        .await?;
    let closed = read_fixture_frame(&mut link.socket, "link close").await?;

    for reply in &replies {
        let refused = matches!(
            reply,
            DataFrame::Reply { result, .. } if matches!(
                result.as_ref(),
                central_link_protocol::ReplyPayload::Workspace(reply)
                    if reply.result == WorkspaceResult::CentralUnavailable
            )
        );
        if !refused {
            return Err(format!("each lapsed member is refused: {reply:?}").into());
        }
    }
    match closed {
        Some(Ok(Message::Close { code, .. }))
            if central_link_protocol::MachineLinkCloseCode::from_code(code.into())
                == Some(central_link_protocol::MachineLinkCloseCode::Expired) =>
        {
            Ok(())
        }
        other => Err(format!("the lapsed link closes after the batch: {other:?}").into()),
    }
}

#[path = "renewal_issuer_cases.rs"]
mod issuer_cases;

#[tokio::test]
async fn a_due_window_resumes_on_the_renewal_reply_at_the_same_injected_time() -> Result<()> {
    use crate::workspace_requests::{
        engine_v2_support as engine, mail::engine_event_support::open_notice_window, support,
    };
    use central_storage::SqlValue;
    use reqwest_websocket::RequestBuilderExt;

    let f = support::Fixture::new().await;
    open_notice_window(&f, 9780).await;
    let runtime = engine::runtime(&f).await;
    let pending = engine::rows(
        &runtime,
        "SELECT due_at,recipient_actor FROM mail_notification_windows ORDER BY recipient_actor",
        vec![],
    )
    .await;
    let Some(SqlValue::Text(time)) = pending.first().and_then(|row| row.first()) else {
        return Err("expected a pending window".into());
    };
    let due = chrono::DateTime::parse_from_rfc3339(time)?.with_timezone(&chrono::Utc);
    let before = due - chrono::Duration::seconds(60);
    engine::set_now(&f, before);
    let _: bool = runtime.control("clock", &before.timestamp_millis()).await?;
    let token = support::fresh_auth(&f.host, &f.caller).token;
    let mut socket = support::http_client_builder()
        .no_proxy()
        .build()?
        .get(format!(
            "{}/v1/organizations/{}/link",
            f.host.public_origin(),
            f.caller.organization_id.as_str()
        ))
        .bearer_auth(token)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    if !matches!(
        fixture::receive(&mut socket).await?,
        DataFrame::Welcome { .. }
    ) {
        return Err("missing welcome".into());
    }
    let point = "beforeRenewalApplyingSample";
    let _: bool = runtime.control("hold-central", &point).await?;
    engine::set_now(&f, due);
    let _: bool = runtime.control("clock", &due.timestamp_millis()).await?;
    let token = support::fresh_auth(&f.host, &f.caller).token;
    fixture::send(
        &mut socket,
        &renew("019f0000-0000-7000-8000-00000000c361", &token)?,
    )
    .await?;
    let _: bool = runtime.control("until-held-central", &point).await?;
    let first = runtime.hold_engine("beforeDueContinuation", "1").await;
    let callbacks: u64 = runtime.control("raw-alarm-count", &()).await?;
    let drive = runtime.dispatch_due_alarm();
    tokio::pin!(drive);
    tokio::select! {
        early=&mut drive=>return Err(format!("alarm bypassed held pass: {early:?}").into()),
        ()=runtime.until_held_engine(first)=>{}
    }
    let notices = "SELECT recipient_actor FROM mail_messages WHERE message_kind='notice' ORDER BY recipient_actor";
    if !engine::rows(&runtime, notices, vec![]).await.is_empty() {
        return Err("a notice fired before the renewal reply".into());
    }
    let attempts = engine::count(
        &runtime,
        "SELECT count(*) FROM engine_work_attempts WHERE machine_kind='notice_window'",
        vec![],
    )
    .await;
    if attempts != 0 {
        return Err(format!("held renewal charged {attempts} notice attempts").into());
    }
    runtime.release_engine(first).await;
    let _: bool = runtime.control("release-central", &point).await?;
    if !matches!(
        fixture::receive(&mut socket).await?,
        DataFrame::MachineTokenRenewal {
            result: TokenRenewalResult::Renewed { central_time, .. }, ..
        } if central_time == due
    ) {
        return Err(format!("expected a renewal reply at {due}").into());
    }
    let done = drive.await?.ok_or("alarm did not run")?;
    if done.windows_fired != pending.len() {
        return Err(format!("fired {} of {} windows", done.windows_fired, pending.len()).into());
    }
    let expected: Vec<_> = pending.iter().map(|row| vec![row[1].clone()]).collect();
    let delivered = engine::rows(&runtime, notices, vec![]).await;
    if delivered != expected {
        return Err(format!("expected notice recipients {expected:?}, got {delivered:?}").into());
    }
    if engine::now(&f) != due {
        return Err(format!("clock moved during renewal from {due}").into());
    }
    let completed = runtime.control::<u64>("raw-alarm-count", &()).await?;
    if completed != callbacks + 1 {
        return Err(format!(
            "expected one alarm callback, count went from {callbacks} to {completed}"
        )
        .into());
    }
    drop(socket);
    f.host.close().await;
    Ok(())
}
