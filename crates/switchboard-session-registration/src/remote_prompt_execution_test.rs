use super::*;
use crate::registration_fixture::{CHILD_ID, PARENT_ID, RegistrationFixture};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_rpc::Envelope;
use std::{future::poll_fn, pin::pin, task::Poll, time::Duration};

#[tokio::test]
async fn disconnected_target_pushes_once_on_the_next_registered_link_without_polling() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let admitted = fixture.link();
    let report = ReportRemotePromptOutcome {
        operation_id: CHILD_ID.parse().unwrap(),
        target_session_id: "worker".parse().unwrap(),
        caller_central_session_id: PARENT_ID.parse().unwrap(),
        outcome: RemotePromptOutcome::Steered {
            turn_approver: None,
        },
    };
    fixture.disconnect();
    let checkpoint = fixture.clock.wait_checkpoint();
    let mut sending = pin!(report_outcome(&registrar, &admitted, &report));
    assert!(
        poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    fixture.clock.advance(Duration::from_secs(3600)).unwrap();
    assert!(
        poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    assert_eq!(fixture.clock.wait_checkpoint(), checkpoint);
    fixture.connect();
    let mut attempts = 0;
    assert!(
        fixture
            .drive(&mut sending, |call| {
                let CentralCall::ReportRemotePromptOutcome(request) = call else {
                    panic!("expected settlement")
                };
                assert_eq!(request.body, report);
                attempts += 1;
                CentralCallReply::ReportRemotePromptOutcome(Envelope {
                    target: request.target.clone(),
                    body: ReportRemotePromptOutcomeReply::Delivered {},
                })
            })
            .await
    );
    assert_eq!(attempts, 1);
}
