use crate::{
    ProviderSessionRegistration, RegisteredFork,
    registration_fixture::{CHILD_ID, RegistrationFixture, parent, session_ref},
};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, EndedSessionCause, RegisterFleetSessionReply,
    RouterEndCause, SessionSecret, SessionSettlement, SessionStartEligibility,
};
use fleet_rpc::Envelope;
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    future::poll_fn,
    pin::{Pin, pin},
    task::Poll,
    time::Duration,
};
use switchboard_session_read_service::ReadSessionDirectory;
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio_util::sync::CancellationToken;

const CHILD: &str = "fork-child";
const RAMP_MS: [u64; 10] = [100, 200, 400, 800, 1600, 3200, 6400, 12800, 25600, 51200];

async fn registered_fork(
    fixture: &RegistrationFixture,
    registrar: &ProviderSessionRegistration,
) -> RegisteredFork {
    registrar.read_custody.install(&mut Vec::new());
    registrar.install_read_scope().await;
    fixture.record_registered_parent(registrar).await;
    let mut record = registrar
        .store
        .lock()
        .await
        .session_record(&parent())
        .await
        .unwrap()
        .unwrap();
    record.resume.requested_mode = Some("default".into());
    let child = fixture
        .drive(
            async {
                let opening = registrar
                    .prepare_owner_fork(&record, CancellationToken::new())
                    .await
                    .unwrap();
                opening
                    .register_fork(session_ref(CHILD), &CancellationToken::new())
                    .await
                    .unwrap()
            },
            |call| match call {
                CentralCall::CheckSessionStartEligibility(call) => {
                    CentralCallReply::CheckSessionStartEligibility(Envelope {
                        target: call.target.clone(),
                        body: SessionStartEligibility::Eligible {
                            workspace_id: fixture.attachment.workspace_id.clone(),
                            binding: call.body.binding().unwrap(),
                        },
                    })
                }
                CentralCall::RegisterFleetSession(call) => {
                    CentralCallReply::RegisterFleetSession(Envelope {
                        target: call.target.clone(),
                        body: RegisterFleetSessionReply::Registered {
                            central_session_id: CHILD_ID.parse().unwrap(),
                            address: workspace_ids::SessionRef {
                                machine_id: fixture.attachment.machine_id.clone(),
                                session_id: CHILD.parse().unwrap(),
                            },
                            secret: SessionSecret::from_bytes(&[0x54; 32]),
                        },
                    })
                }
                _ => panic!("unexpected call during fork registration"),
            },
        )
        .await;
    assert!(
        registrar
            .saved_read_directory_for_test()
            .locate(&CHILD.parse().unwrap())
            .await
            .is_some()
    );
    child
}

fn answer_end(call: &CentralCall, body: EndFleetSessionReply) -> CentralCallReply {
    let CentralCall::EndFleetSession(call) = call else {
        panic!("expected EndFleetSession")
    };
    assert!(
        matches!(&call.body.target, EndSessionTarget::CentralId { session_id, .. } if session_id.as_str() == CHILD_ID)
    );
    assert!(matches!(call.body.cause, RouterEndCause::GivenUp {}));
    CentralCallReply::EndFleetSession(Envelope {
        target: call.target.clone(),
        body,
    })
}

// Drive the actual call lane until the next sleep is armed. A jump across several
// deadlines would hide extra attempts made by a fixed-interval retry loop.
async fn expect_unsettled_end(
    fixture: &RegistrationFixture,
    registrar: &ProviderSessionRegistration,
    mut duty: Pin<&mut impl Future<Output = ()>>,
    delay: Duration,
) {
    let checkpoint = fixture.clock.wait_checkpoint();
    let mut calls = 0;
    let deadline = fixture
        .drive(
            poll_fn(|cx| {
                assert!(duty.as_mut().poll(cx).is_pending(), "gave up the End duty");
                match fixture
                    .clock
                    .active_waits()
                    .into_iter()
                    .find(|wait| wait.id >= checkpoint && wait.first_polled_at.is_some())
                {
                    Some(wait) => Poll::Ready(wait.deadline),
                    None => Poll::Pending,
                }
            }),
            |call| {
                calls += 1;
                assert!(!registrar.read_custody.allows(&session_ref(CHILD)));
                // NoSuchSession cannot settle a binding addressed by its Central ID.
                answer_end(call, EndFleetSessionReply::NoSuchSession {})
            },
        )
        .await;
    assert_eq!(calls, 1);
    assert_eq!(deadline, fixture.clock.monotonic_now().after(delay));
    assert!(!registrar.read_custody.allows(&session_ref(CHILD)));
    assert!(
        registrar
            .saved_read_directory_for_test()
            .locate(&CHILD.parse().unwrap())
            .await
            .is_none()
    );
}

#[tokio::test]
async fn an_unsettled_end_makes_69_calls_in_an_hour_and_keeps_the_fork_hidden() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let child = Box::pin(registered_fork(&fixture, &registrar)).await;
    let stopped = CancellationToken::new();
    let mut duty = pin!(child.give_up(&stopped));

    // Ten waits use 102.3 seconds. Another 58 full minutes fit in the hour.
    for millis in RAMP_MS.into_iter().chain(std::iter::repeat_n(60_000, 58)) {
        let delay = Duration::from_millis(millis);
        expect_unsettled_end(&fixture, &registrar, duty.as_mut(), delay).await;
        fixture.clock.advance(delay).unwrap();
    }
    expect_unsettled_end(&fixture, &registrar, duty.as_mut(), Duration::from_secs(60)).await;
    fixture
        .clock
        .advance(Duration::from_millis(17_700))
        .unwrap();
    assert!(
        poll_fn(|cx| Poll::Ready(duty.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    assert_eq!(
        fixture.clock.monotonic_now(),
        ClockInstant::ZERO.after(Duration::from_secs(3600))
    );
    assert_eq!(registrar.end_calls_for_test(), 69);
    assert!(!registrar.read_custody.allows(&session_ref(CHILD)));
    stopped.cancel();
    duty.await;
    assert!(fixture.clock.active_waits().is_empty());
}

#[tokio::test]
async fn a_new_link_wakes_a_capped_end_immediately_and_restarts_at_100_ms() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let child = Box::pin(registered_fork(&fixture, &registrar)).await;
    let stopped = CancellationToken::new();
    let mut duty = pin!(child.give_up(&stopped));
    for millis in RAMP_MS {
        let delay = Duration::from_millis(millis);
        expect_unsettled_end(&fixture, &registrar, duty.as_mut(), delay).await;
        fixture.clock.advance(delay).unwrap();
    }
    expect_unsettled_end(&fixture, &registrar, duty.as_mut(), Duration::from_secs(60)).await;
    fixture.clock.advance(Duration::from_secs(30)).unwrap();

    let before = fixture.clock.monotonic_now();
    fixture.disconnect();
    fixture.connect();
    expect_unsettled_end(
        &fixture,
        &registrar,
        duty.as_mut(),
        Duration::from_millis(100),
    )
    .await;
    assert_eq!(fixture.clock.monotonic_now(), before);
    fixture.clock.advance(Duration::from_millis(100)).unwrap();
    fixture
        .drive(duty, |call| {
            answer_end(
                call,
                EndFleetSessionReply::Settled {
                    central_session_id: CHILD_ID.parse().unwrap(),
                    address: workspace_ids::SessionRef {
                        machine_id: fixture.attachment.machine_id.clone(),
                        session_id: CHILD.parse().unwrap(),
                    },
                    settlement: SessionSettlement::Ended {
                        cause: EndedSessionCause::GivenUp {},
                        time: fixture
                            .clock
                            .utc_now()
                            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                            .try_into()
                            .unwrap(),
                    },
                },
            )
        })
        .await;
    assert_eq!(registrar.end_calls_for_test(), 13);
    assert!(fixture.clock.active_waits().is_empty());
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&session_ref(CHILD))
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));
}
