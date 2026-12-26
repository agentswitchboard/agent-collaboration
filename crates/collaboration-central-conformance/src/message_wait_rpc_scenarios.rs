//! A delivered direct message gains a reason on the same registered machine link.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat},
    machine_link_boundary::{
        acknowledge_delivered_mail_with_generations, mail_call, mail_fixture_correlation,
        offered_message_with_generation,
    },
    session_link_scenarios::{answer, call, register_session},
};
use central_link_protocol::{
    SessionRequestProof,
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaits, ReportMessageWaitsRpc},
    wake_rpc::WakeSessionCall,
};
use reqwest_websocket::CloseCode;
use workspace_ids::SessionRef;
use workspace_model::{
    central_mail::{CentralMailAnswer, CentralMailResult, MessageStatus},
    message_wait::{MessageStatusDetail, MessageWait, MessageWaitReason, MessageWaitReport},
};

pub async fn recipient_reports_wait_and_sender_reads_it(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let mut socket = fixture.connect_without_capabilities().await?;
    let target = fixture.target()?;
    let org = &target.organization_id;
    let (central_session_id, secret) = register_session(&mut socket, org, "wait-sender").await?;
    let (recipient_id, recipient_secret) =
        register_session(&mut socket, org, "wait-recipient").await?;
    let sender = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "wait-sender".parse()?,
    };
    let recipient = SessionRef {
        machine_id: target.machine_id,
        session_id: "wait-recipient".parse()?,
    };
    let proof = SessionRequestProof {
        central_session_id: central_session_id.clone(),
        secret: secret.clone(),
    };
    let now = chrono::DateTime::from_timestamp(fixture.now_seconds(), 0).ok_or("fixture clock")?;
    let result = mail_call(
        &mut socket,
        &sender,
        &proof,
        0xa501,
        serde_json::json!({
            "kind":"sendMessage", "to":recipient, "body":"waiting for handover",
            "delivery":"auto", "replyTo":null, "sentAt":now,
        }),
    )
    .await?;
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = result else {
        return Err("direct message was not queued".into());
    };
    let offer = offered_message_with_generation(&mut socket).await?;
    assert_eq!(offer.0, message_id);
    acknowledge_delivered_mail_with_generations(
        &mut socket,
        mail_fixture_correlation(0xa502)?,
        vec![offer],
        now,
    )
    .await?;

    let reason = MessageWaitReason::WaitingForApproval;
    let batch = ReportMessageWaits::new(vec![MessageWaitReport {
        message_id: message_id.clone(),
        reason,
        observed_at: now,
    }])
    .ok_or("a single report must fit")?;
    let reply = call::<ReportMessageWaitsRpc>(&mut socket, org, batch).await?;
    answer::<ReportMessageWaitsRpc>(reply, org)?;
    for (session_id, secret, owns_message) in [
        (recipient_id, recipient_secret, false),
        (central_session_id, secret, true),
    ] {
        let query = WakeSessionCall {
            session_id,
            secret,
            input: message_id.clone(),
        };
        let reply = call::<MessageStatusDetailRpc>(&mut socket, org, query).await?;
        let detail = answer::<MessageStatusDetailRpc>(reply, org)?.detail;
        assert_eq!(
            detail,
            owns_message.then_some(MessageStatusDetail {
                status: MessageStatus::Delivered {
                    arrived_at: now,
                    deadline_passed: false
                },
                cutoff: now + chrono::TimeDelta::minutes(15),
                wait: Some(MessageWait {
                    reason,
                    observed_at: now
                }),
            })
        );
    }
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
