use super::*;
use central_link_protocol::person_link_rpc::{JoinRequestDecision, PersonSessionApprovalRefusal};

async fn point_read_race(withdraw: bool) -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        seed(&fixture).await?;
        let id = raise_admission(&fixture).await?;
        let mut reader = owner_socket(&fixture).await?;
        let mut writer = owner_socket(&fixture).await?;
        let request = |body| -> Result<_> { Ok(CentralCall::PersonSessionApproval(Envelope { target: organization()?, body })) };
        let point = request(PersonSessionApprovalOp::ReadSessionApproval { approval_id: id.parse()? })?;
        make_due(&fixture, &id).await?;
        let runtime = fixture.host.central(&fixture.organization_id).await?;
        let mut hold = runtime.hold_governance_expiry_commit();
        let read = send_call(&mut reader, 0x80, point).await?;
        tokio::select! {
            () = hold.until_held() => {}
            answer = answer_to(&mut reader, &read) => return Err(format!("early read: {answer:?}").into()),
        }
        let operation_id = "019f0000-0000-7000-8000-00000000f018".parse()?;
        let approval_id = id.parse()?;
        let op = if withdraw {
            PersonSessionApprovalOp::WithdrawSessionApproval { operation_id, approval_id }
        } else {
            PersonSessionApprovalOp::DecideSessionApproval { operation_id, approval_id, decision: JoinRequestDecision::Approve }
        };
        let write = send_call(&mut writer, 0x81, request(op)?).await?;
        tokio::select! {
            () = runtime.runtime().until_central_waiting(1) => {}
            answer = answer_to(&mut writer, &write) => return Err(format!("write bypassed expiry: {answer:?}").into()),
        }
        hold.release();
        let answer = answer_to(&mut reader, &read).await?;
        assert!(matches!(&answer, TypedCallResult::Answered {
            reply: CentralCallReply::PersonSessionApproval(Envelope { body, .. })
        } if matches!(body.as_ref(), PersonSessionApprovalReply::Approval { approval }
            if approval.approval_id.as_str() == id && approval.state == JoinRequestState::Expired)), "{answer:?}");
        let answer = answer_to(&mut writer, &write).await?;
        assert!(matches!(&answer, TypedCallResult::Answered {
            reply: CentralCallReply::PersonSessionApproval(Envelope { body, .. })
        } if matches!(body.as_ref(), PersonSessionApprovalReply::Refused {
            reason: PersonSessionApprovalRefusal::ApprovalAlreadyTerminal {}
        })), "{answer:?}");
        assert_eq!(expiry_events(&fixture, &id).await?, 1);
        Ok(())
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn session_approval_point_expiry_orders_a_concurrent_withdrawal() -> Result<()> {
    point_read_race(true).await
}

#[tokio::test]
async fn session_approval_point_expiry_orders_a_concurrent_decision() -> Result<()> {
    point_read_race(false).await
}
