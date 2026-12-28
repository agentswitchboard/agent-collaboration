//! Change 6 proof: when a saturated link frees a place and the first recovery
//! authority read fails transiently (`StoreFailure::Unavailable`), the recovery
//! task waits 1 s on the injected clock, retries the authority read once, and
//! delivers the remaining deferred endings.

use std::{collections::BTreeSet, future::Future};

use approval_request_protocol::{CancelReason, DeliverEndingReply, Ending, RegisterRunReply};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCall, approval_rpc::RaiseApprovalRpc,
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use fleet_identity_protocol::EndFleetSessionReply;
use fleet_rpc::Envelope;
use reqwest_websocket::CloseCode;

use super::{connect_deliver_ending_only, count_sql, pipeline_central_calls};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        answer_ending, heartbeat, next_ending, provider_ask, receive_frame, register_run,
        require_receipt, send_frame,
    },
    approval_seed::create_bound,
    parent_approval_scenarios::{LedgerFixture, MacDeliveryEvent},
    session_link_scenarios::{answer as session_answer, end},
};

const OPEN_TYPED_CALL_CAPACITY: usize = 64;
const DEFERRED_ENDINGS: usize = 6;
const TOTAL_ENDINGS: usize = OPEN_TYPED_CALL_CAPACITY + DEFERRED_ENDINGS;

pub async fn full_link_retries_authority_read_after_one_second<F, Fut>(
    fixture: &impl LedgerFixture,
    arm_authority_read_failure: F,
) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = connect_deliver_ending_only(fixture).await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 71, None).await?;
    let baseline = fixture
        .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
        .await?;

    let mut raises = Vec::with_capacity(TOTAL_ENDINGS);
    let mut expected_ids = BTreeSet::new();
    for ordinal in 0..u16::try_from(TOTAL_ENDINGS)? {
        let raise = provider_ask(&target.router_run, &session, ordinal)?;
        expected_ids.insert(raise.request_id().clone());
        raises.push(raise);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x6700, raises)
            .await?
    {
        require_receipt(reply)?;
    }

    let end_cid: CorrelationId = "019f0000-0000-7000-8000-0000000067ff".parse()?;
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: end_cid.clone(),
            request: Box::new(EndFleetSessionRpc::request(Envelope {
                target: organization.clone(),
                body: end(session),
            })),
        }),
    )
    .await?;

    // Hold all 64 open typed-call slots unanswered so the remaining 6 endings
    // hit CapacityFull and defer onto the socket's recovery wake-up.
    let mut end_replied = false;
    let mut seen = BTreeSet::new();
    let mut held = Vec::with_capacity(OPEN_TYPED_CALL_CAPACITY);
    while !end_replied || held.len() < OPEN_TYPED_CALL_CAPACITY {
        match receive_frame(&mut socket).await? {
            LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result,
            }) if correlation_id == end_cid => {
                let ended = session_answer::<EndFleetSessionRpc>(*result, organization)?;
                assert!(matches!(ended, EndFleetSessionReply::Settled { .. }));
                end_replied = true;
            }
            LinkFrame::Data(DataFrame::CallMac {
                correlation_id,
                request,
            }) => {
                let MacCall::DeliverEnding(envelope) = *request else {
                    return Err(format!("expected DeliverEnding, got {request:?}").into());
                };
                if envelope.target != target {
                    return Err("DeliverEnding target mismatch".into());
                }
                let id = envelope.body.request_id().clone();
                assert_eq!(
                    envelope.body.into_ending(),
                    Ending::Cancelled {
                        reason: CancelReason::SessionEnded {},
                    }
                );
                assert!(
                    seen.insert(id.clone()),
                    "duplicate ending {id} during initial saturated offer"
                );
                held.push(correlation_id);
            }
            other => {
                return Err(
                    format!("unexpected frame during saturated session end: {other:?}").into(),
                );
            }
        }
    }

    // Causal barrier: all 6 deferred endings have finished defer_for_capacity
    // and no other select() authority reads remain in flight.
    fixture
        .wait_mac_event_count(
            MacDeliveryEvent::AfterEndingOffer,
            baseline + u64::try_from(DEFERRED_ENDINGS)?,
        )
        .await?;

    // Fail the very first authority read when freeing a place schedules recovery.
    arm_authority_read_failure().await?;

    for correlation_id in held {
        answer_ending(
            &mut socket,
            target.clone(),
            correlation_id,
            DeliverEndingReply::Received {},
        )
        .await?;
    }

    // Wait for all 64 answered offers to finish and confirm no premature
    // delivery arrives before the 1 s retry pause.
    fixture
        .wait_mac_event_count(
            MacDeliveryEvent::AfterEndingOffer,
            baseline + u64::try_from(TOTAL_ENDINGS)?,
        )
        .await?;
    heartbeat(&mut socket).await?;

    // Advance the injected clock by 1 s so the recovery task retries its
    // authority read once and delivers the remaining 6 deferred endings.
    fixture.advance(1).await?;

    for _ in 0..DEFERRED_ENDINGS {
        let (correlation_id, offered) = next_ending(&mut socket, &target).await?;
        let id = offered.request_id().clone();
        assert_eq!(
            offered.into_ending(),
            Ending::Cancelled {
                reason: CancelReason::SessionEnded {},
            }
        );
        assert!(
            seen.insert(id.clone()),
            "ending {id} was delivered more than once after authority-read retry"
        );
        answer_ending(
            &mut socket,
            target.clone(),
            correlation_id,
            DeliverEndingReply::Received {},
        )
        .await?;
    }

    fixture
        .wait_mac_event_count(
            MacDeliveryEvent::AfterEndingOffer,
            baseline + u64::try_from(TOTAL_ENDINGS + DEFERRED_ENDINGS)?,
        )
        .await?;
    assert_eq!(seen, expected_ids);
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
        )
        .await?,
        i64::try_from(TOTAL_ENDINGS)?
    );
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
