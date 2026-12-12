use central_link_client::{ClientAction, LinkClient, WelcomeClockAnchor};
use central_link_protocol::CorrelationId;
use hegel::generators as gs;
use router_clock::ManualClock;
use std::sync::Arc;

use super::*;
use crate::{admitted_lane_socket::AdmittedSocketLane, wire_write_fence::WireWriteFence};

fn admitted_connection() -> AdmittedConnection {
    let central_time = "2030-01-01T00:00:00Z".parse().unwrap();
    let mut client = LinkClient::new(
        "01890f2e-7b4c-7cc0-98c4-000000000002".parse().unwrap(),
        Arc::new(ManualClock::new(central_time)),
    );
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("fixture expected its initial attempt");
    };
    AdmittedConnection {
        connection: attempt,
        clock_anchor: WelcomeClockAnchor {
            central_time,
            observed_at: ClockInstant::ZERO,
        },
    }
}

fn prepared(connection: ConnectionAttempt) -> (LaneRequest, oneshot::Receiver<LaneResult>) {
    let (settled, receiver) = oneshot::channel();
    let id: CorrelationId = "01890f2e-7b4c-7cc0-98c4-000000000001".parse().unwrap();
    (
        LaneRequest {
            claim: QueueClaim::default(),
            connection,
            send_before: ClockInstant::ZERO.after(std::time::Duration::from_secs(3)),
            wire: "test".to_owned(),
            expected: ExpectedReply::RequestStatus(id),
            settled,
        },
        receiver,
    )
}

#[test]
fn submitter_paused_after_admission_cannot_enqueue_after_final_withdrawal() {
    let (handle, mut owner) = link_lane_channel();
    let admitted = admitted_connection();
    let write_fence = WireWriteFence::new(Arc::new(ManualClock::new(
        admitted.clock_anchor.central_time,
    )));
    let mut socket = AdmittedSocketLane::new(&owner, &write_fence);
    assert!(socket.admit(admitted.clone()));

    // A submitter has already taken the fast-path observation of A. The
    // actual handoff is held until the owner has retired and drained A.
    assert!(handle.is_admitted(&admitted.connection));
    let (late, _) = prepared(admitted.connection.clone());
    let (accepted, mut disposition) = prepared(admitted.connection);
    assert_eq!(
        handle.intake.enqueue(&handle.commands, accepted).map(drop),
        Ok(())
    );
    drop(socket);
    owner.reject_queued();
    assert_eq!(
        disposition.try_recv(),
        Ok(LaneResult::Untouched(
            UntouchedCommand::ConnectionUnavailable
        ))
    );

    assert_eq!(
        handle.intake.enqueue(&handle.commands, late).map(drop),
        Err(UntouchedCommand::ConnectionUnavailable)
    );
    assert!(owner.commands.try_recv().is_err());
    assert!(handle.watch_admitted().borrow().is_none());
}

#[test]
fn the_queue_admits_exactly_its_capacity_and_refuses_the_next_as_writer_busy() {
    // Arrange
    let (handle, mut owner) = link_lane_channel();
    let admitted = admitted_connection();
    let write_fence = WireWriteFence::new(Arc::new(ManualClock::new(
        admitted.clock_anchor.central_time,
    )));
    let mut socket = AdmittedSocketLane::new(&owner, &write_fence);
    assert!(socket.admit(admitted.clone()));

    // Act
    let admissions: Vec<_> = (0..OPERATION_CAPACITY)
        .map(|_| {
            let (request, _) = prepared(admitted.connection.clone());
            handle.intake.enqueue(&handle.commands, request).map(drop)
        })
        .collect();
    let (overflow, _) = prepared(admitted.connection);
    let refused = handle.intake.enqueue(&handle.commands, overflow).map(drop);

    // Assert
    assert!(admissions.iter().all(Result::is_ok), "{admissions:?}");
    assert_eq!(refused, Err(UntouchedCommand::WriterBusy));
    let mut queued = 0;
    while owner.commands.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(
        queued, OPERATION_CAPACITY,
        "the refused command never entered the queue"
    );
}

#[derive(Clone, Copy, Debug)]
enum IntakeStep {
    AdmitFirst,
    AdmitSecond,
    SubmitFirst,
    SubmitSecond,
    /// Up to 20 submissions on the connection currently admitted, enough to fill the queue.
    Burst,
    Withdraw,
}

/// How many generated submissions reached each intake outcome across the whole campaign.
#[derive(Debug, Default)]
struct IntakeReach {
    accepted: usize,
    queue_full: usize,
    connection_unavailable: usize,
    settled_at_withdrawal: usize,
}

#[test]
fn generated_handoffs_settle_every_accepted_command_and_reach_every_intake_outcome() {
    // Act
    let mut reached = IntakeReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| intake_history(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(125))
        .run();

    // Assert: the campaign filled the queue, not only kept the model.
    assert!(reached.accepted > 0, "{reached:?}");
    assert!(reached.queue_full > 0, "{reached:?}");
    assert!(reached.connection_unavailable > 0, "{reached:?}");
    assert!(reached.settled_at_withdrawal > 0, "{reached:?}");
}

fn intake_history(case: &hegel::TestCase, reached: &mut IntakeReach) {
    let generated = case.draw(
        gs::vecs(gs::sampled_from(vec![
            IntakeStep::AdmitFirst,
            IntakeStep::AdmitSecond,
            IntakeStep::SubmitFirst,
            IntakeStep::SubmitSecond,
            IntakeStep::Burst,
            IntakeStep::Withdraw,
        ]))
        .max_size(40),
    );
    let (handle, mut owner) = link_lane_channel();
    let first = admitted_connection();
    let second = admitted_connection();
    let write_fence =
        WireWriteFence::new(Arc::new(ManualClock::new(first.clock_anchor.central_time)));
    let mut current: Option<&ConnectionAttempt> = None;
    let mut accepted = Vec::new();
    let mut owner_socket = None;

    for step in generated.into_iter().chain([IntakeStep::Withdraw]) {
        match step {
            IntakeStep::AdmitFirst | IntakeStep::AdmitSecond if owner_socket.is_none() => {
                let view = if matches!(step, IntakeStep::AdmitFirst) {
                    &first
                } else {
                    &second
                };
                let mut socket = AdmittedSocketLane::new(&owner, &write_fence);
                assert!(socket.admit(view.clone()));
                owner_socket = Some(socket);
                current = Some(&view.connection);
            }
            IntakeStep::SubmitFirst | IntakeStep::SubmitSecond | IntakeStep::Burst => {
                let (connection, submissions) = match step {
                    IntakeStep::SubmitFirst => (&first.connection, 1),
                    IntakeStep::SubmitSecond => (&second.connection, 1),
                    _ => (
                        current.unwrap_or(&first.connection),
                        case.draw(gs::integers::<usize>().min_value(1).max_value(20)),
                    ),
                };
                for _ in 0..submissions {
                    let (request, disposition) = prepared(connection.clone());
                    let expected = if current != Some(connection) {
                        Err(UntouchedCommand::ConnectionUnavailable)
                    } else if accepted.len() >= OPERATION_CAPACITY {
                        Err(UntouchedCommand::WriterBusy)
                    } else {
                        Ok(())
                    };
                    assert_eq!(
                        handle.intake.enqueue(&handle.commands, request).map(drop),
                        expected,
                        "{step:?}"
                    );
                    match expected {
                        Ok(()) => {
                            reached.accepted += 1;
                            accepted.push(disposition);
                        }
                        Err(UntouchedCommand::WriterBusy) => reached.queue_full += 1,
                        Err(_) => reached.connection_unavailable += 1,
                    }
                }
            }
            IntakeStep::Withdraw => {
                drop(owner_socket.take());
                owner.reject_queued();
                current = None;
                for mut disposition in accepted.drain(..) {
                    assert_eq!(
                        disposition.try_recv(),
                        Ok(LaneResult::Untouched(
                            UntouchedCommand::ConnectionUnavailable
                        )),
                        "accepted commands must settle at retirement"
                    );
                    reached.settled_at_withdrawal += 1;
                }
            }
            IntakeStep::AdmitFirst | IntakeStep::AdmitSecond => {}
        }
    }
}

#[test]
fn queued_command_expires_at_admission_deadline_even_after_flush() {
    use router_clock::RuntimeClock;
    use std::time::Duration;

    let (handle, mut owner) = link_lane_channel();
    let admitted = admitted_connection();
    let clock = Arc::new(ManualClock::new(admitted.clock_anchor.central_time));
    let fence = WireWriteFence::new(clock.clone());
    let mut socket = AdmittedSocketLane::new(&owner, &fence);
    assert!(socket.admit(admitted.clone()));
    let (mut request, mut result) = prepared(admitted.connection);
    request.send_before = clock.monotonic_now().after(Duration::from_secs(25));
    handle
        .intake
        .enqueue(&handle.commands, request)
        .map(drop)
        .unwrap();

    clock.advance(Duration::from_secs(15)).unwrap();
    let began = clock.monotonic_now();
    let queued = owner.commands.try_recv().unwrap();
    assert!(matches!(
        socket.offer(queued, began),
        crate::admitted_lane_socket::FrameOffer::Queued { .. }
    ));
    assert!(socket.start_write());
    clock.advance(Duration::from_secs(2)).unwrap();
    socket.finish_write(began, clock.monotonic_now());

    clock.advance(Duration::from_secs(7)).unwrap();
    socket.expire(clock.monotonic_now());
    assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    clock.advance(Duration::from_secs(1)).unwrap();
    socket.expire(clock.monotonic_now());
    assert_eq!(result.try_recv(), Ok(LaneResult::SingleLost));
}
