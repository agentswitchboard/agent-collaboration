use super::*;
use crate::registration_fixture::{RegistrationFixture, parent};
use std::time::Duration;

#[tokio::test]
async fn title_retry_stays_parked_for_ten_minutes_then_observes_a_new_registration() {
    let mut fixture = RegistrationFixture::new().await;
    let registration = fixture.open_registrar().await;
    let stopped = CancellationToken::new();
    let target = parent();
    let initial = registration
        .title_lanes
        .offer(&target, "First".parse().unwrap(), &stopped)
        .unwrap();
    let mut titles = initial.titles;
    titles.borrow_and_update();
    let current = fixture.link();
    let retry = await_retry(
        &registration.calls,
        Some(&current),
        &mut titles,
        &stopped,
        registration.clock.as_ref(),
        (None, None),
    );
    tokio::pin!(retry);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    fixture.clock.advance(Duration::from_secs(600)).unwrap();
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    fixture.disconnect();
    fixture.connect();
    assert!(matches!(
        retry.as_mut().poll(&mut cx),
        std::task::Poll::Ready(Ok(TitleWake::Event))
    ));
}

#[tokio::test]
async fn unanswered_title_retries_on_same_link_then_parks_until_reconnect() {
    use central_link_protocol::{CentralCall, CentralCallReply};
    use router_clock::ClockNow as _;
    use std::{future::poll_fn, task::Poll};
    for (failures, reconnect) in [(1, true), (3, true), (3, false)] {
        let (mut fixture, mut socket) = RegistrationFixture::with_heartbeats(!reconnect).await;
        let registration = fixture.open_registrar().await;
        fixture.record_registered_parent(&registration).await;
        let target = parent();
        let stopped = CancellationToken::new();
        let lane = registration
            .title_lanes
            .offer(&target, "First".parse().unwrap(), &stopped)
            .unwrap();
        let mut task = std::pin::pin!(project_titles(
            &registration,
            None,
            &target,
            lane.id,
            lane.titles,
            &stopped
        ));
        let mut pending = None;
        for delay in [5, 30, 0].into_iter().take(failures) {
            let call = poll_fn(|cx| {
                assert!(task.as_mut().poll(cx).is_pending());
                fixture
                    .expire_unanswered_call()
                    .map_or(Poll::Pending, Poll::Ready)
            })
            .await;
            let CentralCall::UpdateSessionTitle(request) = call else {
                panic!("expected title")
            };
            assert_eq!(pending.get_or_insert(request.body.clone()), &request.body);
            assert!(
                poll_fn(|cx| Poll::Ready(task.as_mut().poll(cx)))
                    .await
                    .is_pending()
            );
            let waits = fixture.clock.active_waits();
            if !reconnect && delay == 0 {
                assert_eq!(waits.len(), 1);
                assert_eq!(waits[0].deadline, fixture.clock.monotonic_now());
                socket.as_mut().unwrap().heartbeat().await.unwrap();
                for _ in 0..3 {
                    assert!(
                        poll_fn(|cx| Poll::Ready(task.as_mut().poll(cx)))
                            .await
                            .is_pending()
                    );
                    assert!(fixture.expire_unanswered_call().is_none());
                    fixture.clock.advance(Duration::from_secs(20)).unwrap();
                    socket.as_mut().unwrap().heartbeat().await.unwrap();
                }
            } else if delay == 0 {
                assert!(waits.is_empty());
                fixture.clock.advance(Duration::from_secs(600)).unwrap();
                assert!(
                    poll_fn(|cx| Poll::Ready(task.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                assert!(fixture.expire_unanswered_call().is_none());
                fixture.disconnect();
                fixture.connect();
            } else {
                assert_eq!(waits.len(), 1 + usize::from(!reconnect));
                let step = Duration::from_secs(delay);
                assert_eq!(
                    waits.last().unwrap().deadline,
                    fixture.clock.monotonic_now().after(step)
                );
                if !reconnect && delay == 30 {
                    for seconds in [5, 20] {
                        fixture.clock.advance(Duration::from_secs(seconds)).unwrap();
                        socket.as_mut().unwrap().heartbeat().await.unwrap();
                    }
                    fixture.clock.advance(Duration::from_secs(5)).unwrap();
                } else {
                    fixture.clock.advance(step).unwrap();
                    if !reconnect {
                        socket.as_mut().unwrap().heartbeat().await.unwrap();
                    }
                }
            }
        }
        let mut delivered = 0;
        let result = fixture
            .drive(task, |call| {
                let CentralCall::UpdateSessionTitle(request) = call else {
                    panic!("expected title")
                };
                assert_eq!(pending.as_ref(), Some(&request.body));
                delivered += 1;
                CentralCallReply::UpdateSessionTitle(fleet_rpc::Envelope {
                    target: request.target.clone(),
                    body: fleet_identity_protocol::UpdateSessionTitleReply::Applied {
                        title_seq: request.body.title_seq,
                    },
                })
            })
            .await;
        assert!(matches!(result, RouterTitlePublishError::LaneEnded));
        assert_eq!(delivered, 1);
        if let Some(socket) = socket {
            assert_eq!(socket.calls().owed_slots_for_test(), 0);
        }
    }
}
