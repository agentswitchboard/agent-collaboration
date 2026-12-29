use switchboard_coordination_ports::message_tools::MessageSubmitRefusal;
use switchboard_message_custody::custody_submission::SubmitRefusal;

use super::submit_refusal;

#[test]
fn an_unadmitted_sender_keeps_its_own_code_apart_from_central_unavailable() {
    // Arrange
    let cases = [
        (SubmitRefusal::LinkBusy, MessageSubmitRefusal::LinkBusy),
        (
            SubmitRefusal::SendWindowElapsed,
            MessageSubmitRefusal::SendWindowElapsed,
        ),
        (
            SubmitRefusal::RunNotRegistered,
            MessageSubmitRefusal::RunNotRegistered,
        ),
        (
            SubmitRefusal::InvalidFrame,
            MessageSubmitRefusal::InvalidRequest,
        ),
        (
            SubmitRefusal::SessionNotAdmitted,
            MessageSubmitRefusal::SessionNotAdmitted,
        ),
        (
            SubmitRefusal::CentralUnavailable,
            MessageSubmitRefusal::CentralUnavailable,
        ),
    ];

    for (custody, expected) in cases {
        let shown = format!("{custody:?}");

        // Act
        let projected = submit_refusal(custody);

        // Assert
        assert_eq!(projected, expected, "{shown}");
    }
}

#[tokio::test]
async fn delivery_status_uses_the_old_read_only_for_an_unsupported_call_with_time_left() {
    use super::{MessageDeliveryObservation, MessageStatus, delivery_observation};
    use crate::message_wait_link::MessageWaitLink;
    use central_link_protocol::{
        CentralCall, CentralCallReply, SessionRequestProof, WorkLinkEnrollment,
        message_wait_rpc::MessageStatusDetailReply, wake_rpc::SessionSecret,
    };
    use futures_util::FutureExt;
    use router_clock::{ManualClock, RuntimeClock};
    use std::{cell::Cell, sync::Arc, time::Duration};
    use switchboard_central_link::central_call_lane::CentralCallHandle;
    use switchboard_message_custody::{
        custody_link::IMMEDIATE_COMMAND_WINDOW,
        message_waits::MessageWaitPort,
        session_proof::{
            LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
        },
    };
    use workspace_ids::{MessageId, SessionRef};
    use workspace_model::message_wait::{MessageStatusDetail, MessageWait, MessageWaitReason};

    struct Proof;
    impl RequestSessionProofProvider for Proof {
        fn current_local_binding<'a>(&'a self, _: &'a SessionRef) -> LocalSessionBindingFuture<'a> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn current_proof<'a>(&'a self, _: &'a SessionRef) -> RequestSessionProofFuture<'a> {
            Box::pin(std::future::ready(Ok(SessionRequestProof {
                central_session_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
                secret: SessionSecret::from_bytes(&[7; 32]),
            })))
        }
    }

    #[derive(Clone, Copy)]
    enum Response {
        Detail,
        UnknownCall,
        Timeout,
        StalledLegacy,
    }
    for response in [
        Response::Detail,
        Response::UnknownCall,
        Response::Timeout,
        Response::StalledLegacy,
    ] {
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
        let sender = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
            session_id: "sender".parse().unwrap(),
        };
        let enrollment = WorkLinkEnrollment {
            machine_id: sender.machine_id.clone(),
            organization_id: "019f0000-0000-7000-8000-000000000001"
                .to_owned()
                .try_into()
                .unwrap(),
            enrollment_id: "019f0000-0000-7000-8000-000000000010"
                .to_owned()
                .try_into()
                .unwrap(),
        };
        let calls = CentralCallHandle::default();
        let attempt = calls
            .open_fresh_link_for_test(clock.clone(), enrollment)
            .unwrap();
        let link = MessageWaitLink::new(calls.clone(), Some(Arc::new(Proof)), clock.clone());
        let message: MessageId = "019f0000-0000-7000-8000-000000000004".parse().unwrap();
        let now = clock.utc_now();
        let detail = MessageStatusDetail {
            status: MessageStatus::Delivered {
                arrived_at: now,
                deadline_passed: false,
            },
            wait: Some(MessageWait {
                reason: MessageWaitReason::WaitingForApproval,
                observed_at: now,
            }),
            cutoff: now + Duration::from_secs(900),
        };
        let deadline = clock.monotonic_now().after(IMMEDIATE_COMMAND_WINDOW);
        let legacy_calls = Cell::new(0);
        let mut status = std::pin::pin!(delivery_observation(
            clock.as_ref(),
            |until| link.detail(&sender, message.clone(), until),
            async |until| {
                assert_eq!(until, deadline);
                legacy_calls.set(legacy_calls.get() + 1);
                if matches!(response, Response::StalledLegacy) {
                    std::future::pending::<()>().await;
                }
                Ok(Some(detail.status))
            },
        ));
        assert!(status.as_mut().now_or_never().is_none());
        let expected = match response {
            Response::Detail => {
                calls
                    .take_and_answer_next_for_test(&attempt, clock.clone(), |request| {
                        let CentralCall::MessageStatusDetail(envelope) = request else {
                            panic!("expected detail call")
                        };
                        assert_eq!(envelope.body.input, message);
                        let reply = MessageStatusDetailReply {
                            detail: Some(detail),
                        };
                        CentralCallReply::MessageStatusDetail(
                            serde_json::from_value(serde_json::json!({
                                "target":envelope.target, "body":reply
                            }))
                            .unwrap(),
                        )
                    })
                    .unwrap();
                MessageDeliveryObservation::Detailed(detail)
            }
            Response::UnknownCall | Response::StalledLegacy => {
                clock
                    .advance(IMMEDIATE_COMMAND_WINDOW - Duration::from_secs(1))
                    .unwrap();
                assert!(matches!(
                    calls.refuse_unknown_call_for_test(&attempt, clock.clone()),
                    Some(CentralCall::MessageStatusDetail(_))
                ));
                if matches!(response, Response::StalledLegacy) {
                    assert!(status.as_mut().now_or_never().is_none());
                    assert_eq!(legacy_calls.get(), 1);
                    clock.advance(Duration::from_secs(1)).unwrap();
                    MessageDeliveryObservation::Unknown
                } else {
                    MessageDeliveryObservation::Checked(detail.status)
                }
            }
            Response::Timeout => {
                clock.advance(IMMEDIATE_COMMAND_WINDOW).unwrap();
                MessageDeliveryObservation::Unknown
            }
        };
        assert_eq!(status.as_mut().now_or_never(), Some(expected));
        assert_eq!(
            legacy_calls.get(),
            usize::from(matches!(
                response,
                Response::UnknownCall | Response::StalledLegacy
            ))
        );
    }
}
