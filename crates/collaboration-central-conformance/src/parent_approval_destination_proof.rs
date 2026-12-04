use super::{
    Chain, ParentApprovalProof, ParentSetup, Result, acknowledge_notice, approval_state, call,
    next_ending, option, text, typed_id,
};
use crate::approval_link_scenarios::ApprovalLinkFixture;
use approval_request_protocol::{
    ApprovalDestination, ApprovalNoticeReply, DecideApprovalAsSessionReply, PassOnApprovalReply,
};
use central_link_protocol::{LinkCallRefusal, TypedCallResult};
use central_storage::{SqlValue, Statement};

pub(super) async fn corrupt_destination(
    fixture: &impl ApprovalLinkFixture,
    proof: ParentApprovalProof,
) -> Result<()> {
    use super::super::delivery_cases::observe_no_recovered_notice;
    use approval_request_protocol::ReadApprovalForSessionRequest;
    use central_link_protocol::approval_rpc::ReadApprovalForSessionRpc;
    use reqwest_websocket::CloseCode;

    let has_chain = matches!(
        proof,
        ParentApprovalProof::ForwardAtDeadline | ParentApprovalProof::BackwardsDestination
    );
    let mut setup = ParentSetup::open(
        fixture,
        if has_chain {
            Chain::ThreeLevels
        } else {
            Chain::Direct
        },
    )
    .await?;
    let id = setup.approval.request_id().clone();
    if has_chain {
        fixture.advance(1).await?;
        let grandparent = setup
            .grandparent
            .as_ref()
            .ok_or("missing grandparent")?
            .session_id
            .clone();
        let reply = setup.pass(id.clone(), typed_id(0x72e1)?).await?;
        assert_eq!(
            reply,
            PassOnApprovalReply::PassedOn {
                to: ApprovalDestination::Session {
                    session_id: grandparent.clone()
                },
            }
        );
        acknowledge_notice(
            &mut setup.socket,
            &setup.target,
            &grandparent,
            &id,
            ApprovalNoticeReply::Received {},
        )
        .await?;
        if matches!(proof, ParentApprovalProof::BackwardsDestination) {
            fixture.advance(1).await?;
            let next = setup.grandparent.take().ok_or("missing grandparent")?;
            let prior = std::mem::replace(&mut setup.parent, next);
            assert_eq!(
                setup.pass(id.clone(), typed_id(0x72e2)?).await?,
                PassOnApprovalReply::PassedOn {
                    to: ApprovalDestination::People {}
                }
            );
            setup.parent = prior;
        }
    }
    if matches!(proof, ParentApprovalProof::ReadAfterEnding) {
        assert!(matches!(
            setup
                .decide(id.clone(), typed_id(0x72e3)?, option(1)?)
                .await?,
            DecideApprovalAsSessionReply::SavedDecision { .. }
        ));
        let (correlation, _) = next_ending(&mut setup.socket, &setup.target).await?;
        crate::approval_link_scenarios::answer_ending(
            &mut setup.socket,
            setup.target.clone(),
            correlation,
            approval_request_protocol::DeliverEndingReply::Received {},
        )
        .await?;
        crate::approval_link_scenarios::observe_received(fixture, &setup.approval).await?;
    }
    let receipt = fixture
        .read(Statement {
            sql: "SELECT first_saved_at, deadline_ms FROM approval_lifecycle_requests WHERE request_id=?",
            args: vec![text(id.as_str())],
        })
        .await?;
    let [record] = receipt.rows.as_slice() else {
        return Err("missing approval record".into());
    };
    let [SqlValue::Text(first_save), SqlValue::Integer(deadline)] = record.as_slice() else {
        return Err("invalid saved window".into());
    };
    let deadline = approval_request_protocol::CentralTime::from_timestamp_millis(deadline.get())
        .ok_or("invalid deadline")?;
    let following = (deadline - chrono::Duration::seconds(10))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let edge = deadline.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (sql, args) = match proof {
        ParentApprovalProof::PositionGap => (
            "UPDATE approval_request_destinations SET position=2 WHERE position=0 AND approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?)",
            vec![text(id.as_str())],
        ),
        ParentApprovalProof::InvalidReadFact => (
            "UPDATE approval_request_destinations SET first_read_at='invalid' WHERE position=0 AND approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?)",
            vec![text(id.as_str())],
        ),
        ParentApprovalProof::ForwardAtDeadline => (
            "UPDATE approval_request_destinations SET created_at=?1,raised_notice_at=?1,updated_at=?1 WHERE position=1 AND approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?2)",
            vec![text(&edge), text(id.as_str())],
        ),
        ParentApprovalProof::BackwardsDestination => (
            "UPDATE approval_request_destinations SET created_at=?1 WHERE position=2 AND approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?2)",
            vec![text(first_save), text(id.as_str())],
        ),
        ParentApprovalProof::ReadAfterEnding => (
            "UPDATE approval_request_destinations SET first_read_at=?1,updated_at=?1 WHERE position=0 AND approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?2)",
            vec![text(&following), text(id.as_str())],
        ),
        _ => return Err("unknown destination corruption fixture".into()),
    };
    fixture.fixture_write(Statement { sql, args }).await?;
    let before = approval_state(fixture).await?;
    assert_eq!(
        call::<ReadApprovalForSessionRpc>(
            &mut setup.socket,
            &setup.target.organization_id,
            setup
                .parent
                .request(ReadApprovalForSessionRequest { request_id: id }),
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault
        }
    );
    assert_eq!(approval_state(fixture).await?, before);
    setup.socket.close(CloseCode::Normal, None).await?;
    fixture.arm_notice_recovery().await?;
    let mut socket = fixture.connect().await?;
    observe_no_recovered_notice(fixture, &mut socket).await?;
    assert_eq!(approval_state(fixture).await?, before);
    Ok(())
}
