use super::*;
use crate::{admitted_lane_policy::ExpectedReply, link_lane::link_lane_channel};
use central_link_client::{ClientAction, LinkClient, WelcomeClockAnchor};
use central_link_protocol::{LinkCallRefusal, RequestStatusAnswer};
use hegel::generators as gs;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::time::Duration;

fn correlation(index: usize) -> CorrelationId {
    format!("01934a50-1000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

fn offer(
    lane: &mut AdmittedSocketLane<'_>,
    id: usize,
) -> (FrameOffer, oneshot::Receiver<LaneResult>) {
    offer_expected(lane, ExpectedReply::RequestStatus(correlation(id)))
}

fn offer_expected(
    lane: &mut AdmittedSocketLane<'_>,
    expected: ExpectedReply,
) -> (FrameOffer, oneshot::Receiver<LaneResult>) {
    let (settled, rx) = oneshot::channel();
    let request = LaneRequest {
        claim: Default::default(),
        connection: lane.admitted_connection().unwrap().connection.clone(),
        send_before: ClockInstant::ZERO.after(Duration::from_secs(10)),
        settle_before: None,
        wire: "fixture".into(),
        expected,
        settled,
    };
    (lane.offer(request, ClockInstant::ZERO), rx)
}

#[test]
fn one_socket_keeps_live_work_and_recycles_only_settled_correlations() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let count = case.draw(gs::integers::<usize>().min_value(9200).max_value(9500));
        let reject_every = case.draw(gs::integers::<usize>().min_value(5).max_value(23));
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
        let mut client = LinkClient::new(
            "01890f2e-7b4c-7cc0-98c4-000000000002".parse().unwrap(),
            clock.clone(),
        );
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            panic!("missing attempt")
        };
        let (_handle, owner) = link_lane_channel();
        let fence = WireWriteFence::new(clock.clone());
        let mut lane = AdmittedSocketLane::new(&owner, &fence);
        let now = ClockInstant::ZERO;
        assert!(lane.admit(AdmittedConnection {
            connection: attempt.clone(),
            clock_anchor: WelcomeClockAnchor {
                central_time: clock.utc_now(),
                observed_at: now
            }
        }));
        for index in 0..count {
            let (offered, mut result) = offer(&mut lane, index);
            assert!(matches!(offered, FrameOffer::Queued { .. }));
            if index == 4096 {
                // The outbound lane is serial. Recycle the other direction while it is busy.
                for incoming in 0..count {
                    assert_eq!(
                        lane.admit_unknown_mac_call(correlation(incoming)),
                        MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
                    );
                    assert!(!lane.can_offer());
                }
                assert!(matches!(offer(&mut lane, index).0, FrameOffer::Declined));
            }
            if index % reject_every == 1 {
                lane.reject_write(UntouchedCommand::SinkRejected);
                assert_eq!(
                    result.try_recv(),
                    Ok(LaneResult::Untouched(UntouchedCommand::SinkRejected))
                );
            } else {
                assert!(lane.start_write());
                lane.finish_write(now, now);
                lane.reply(
                    &attempt,
                    SocketReply::RequestStatus {
                        correlation_id: correlation(index),
                        result: Box::new(RequestStatusAnswer::NotFound),
                    },
                    now,
                    clock.as_ref(),
                );
                assert!(matches!(
                    result.try_recv(),
                    Ok(LaneResult::SingleAnswered { .. })
                ));
            }
            assert_eq!(lane.used_correlations.len(), (index + 1).min(4096));
            assert_eq!(lane.recent_correlations.len(), lane.used_correlations.len());
            let (duplicate, mut rejected) = offer(&mut lane, index);
            assert!(matches!(duplicate, FrameOffer::Declined));
            assert_eq!(
                rejected.try_recv(),
                Ok(LaneResult::Untouched(UntouchedCommand::InvalidFrame))
            );
        }
        let expected: VecDeque<_> = (count - 4096..count).map(correlation).collect();
        assert_eq!(lane.used_correlations, expected.iter().cloned().collect());
        assert_eq!(lane.recent_correlations, expected);
        check_partial_batch(
            &mut lane,
            clock.as_ref(),
            &attempt,
            case.draw(gs::integers::<u8>().min_value(2).max_value(9)),
        );
        assert!(matches!(
            offer(&mut lane, count - 4097).0,
            FrameOffer::Queued { .. }
        ));
    })
    .settings(hegel::Settings::new().test_cases(8).seed(Some(0x0189)))
    .run();
}
fn check_partial_batch(
    lane: &mut AdmittedSocketLane<'_>,
    clock: &dyn RuntimeClock,
    attempt: &ConnectionAttempt,
    width: u8,
) {
    use crate::admitted_lane_policy::tests::write_request;
    use central_link_protocol::{LinkRequestBatch, ReplyPayload};
    let members: Vec<_> = (1..=width).map(write_request).collect();
    let mut history = lane.recent_correlations.clone();
    let ids: Vec<_> = members
        .iter()
        .map(|member| member.correlation_id().clone())
        .collect();
    let last = members.last().unwrap();
    let answer = SocketReply::Request {
        correlation_id: last.correlation_id().clone(),
        result: Box::new(ReplyPayload::central_unavailable(last.payload())),
    };
    let batch = LinkRequestBatch::new(members).unwrap();
    let (queued, mut receipt) = offer_expected(lane, ExpectedReply::batch(&batch));
    assert!(matches!(queued, FrameOffer::Queued { .. }));
    assert!(lane.start_write());
    lane.finish_write(ClockInstant::ZERO, ClockInstant::ZERO);
    for _ in 0..2 {
        lane.reply(attempt, answer.clone(), ClockInstant::ZERO, clock);
        assert_eq!(lane.recent_correlations, history);
        assert!(!lane.can_offer());
    }
    lane.expire(lane.reply_deadline().unwrap());
    assert!(matches!(receipt.try_recv(), Ok(LaneResult::Batch(_))));
    for id in ids {
        history.pop_front();
        history.push_back(id);
    }
    assert_eq!(lane.recent_correlations, history);
    let mut overlap = vec![write_request(0), write_request(width)];
    let fresh = overlap.first().unwrap().correlation_id().clone();
    overlap.reverse();
    let duplicate = LinkRequestBatch::new(overlap).unwrap();
    let (declined, mut rejected) = offer_expected(lane, ExpectedReply::batch(&duplicate));
    assert!(matches!(declined, FrameOffer::Declined));
    assert_eq!(
        rejected.try_recv(),
        Ok(LaneResult::Untouched(UntouchedCommand::InvalidFrame))
    );
    assert_eq!(lane.recent_correlations, history);
    assert!(!lane.used_correlations.contains(&fresh));
    assert_eq!(lane.used_correlations, history.into_iter().collect());
}
