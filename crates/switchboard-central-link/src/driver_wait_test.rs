//! What the driver publishes about its waits while its run registration waits for a retry:
//! busy while a heartbeat it wrote waits for its pong (a journey driving a manual clock must
//! not move time under it), and the registration's retry once the pong has arrived.

use std::time::Duration;

use central_link_protocol::{CentralCall, DataFrame, LinkFrame};
use futures_util::{FutureExt as _, SinkExt as _};
use router_clock::RuntimeClock as _;
use tokio::sync::watch;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

use super::control_write::{
    complete_registration, fresh_driver, read_frame, send_welcome, start_attempt,
};
use super::{Control, HeartbeatFixture, elapsed_tick, test_settings};
use crate::{
    driver_wait::{DriverWait, observe_driver_waits},
    lane_writer::tests::BufferedFixture,
    link_driver::SocketAttemptTiming,
    link_lane::link_lane_channel,
    link_policy::{LinkStatus, RegistrationFailure},
};

/// The run registration's first retry after a failure (`run_registration` `FIRST_RETRY`).
const FIRST_REGISTRATION_RETRY: Duration = Duration::from_secs(1);

#[tokio::test]
async fn a_registration_retry_is_published_only_once_no_heartbeat_waits_for_its_pong() {
    // Arrange: a welcomed socket whose run registration Central never answers.
    let fixture = HeartbeatFixture::new();
    let (_lane, mut owner) = link_lane_channel();
    let mut driver = fresh_driver(&fixture, 1);
    let attempt = start_attempt(&mut driver, 1);
    let (_settings_tx, mut settings) = watch::channel(test_settings());
    let (shutdown_tx, mut shutdown) = watch::channel(false);
    let mut control = Control {
        settings: &mut settings,
        shutdown: &mut shutdown,
        observed: test_settings(),
    };
    let BufferedFixture {
        socket,
        peer,
        boundary,
        ..
    } = BufferedFixture::with_clock(fixture.clock.clone(), 1024).await;
    let mut peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
    let (published, waits) = watch::channel(DriverWait::Busy);
    let mut drive = Box::pin(observe_driver_waits(
        published,
        driver.drive_socket(
            socket,
            &attempt,
            &1,
            SocketAttemptTiming {
                started: elapsed_tick(0),
                writes: &boundary,
            },
            &mut control,
            &mut owner,
        ),
    ));
    send_welcome(&mut peer, &fixture, 120).await;
    assert!(drive.as_mut().now_or_never().is_none());
    assert!(matches!(
        read_frame(&mut peer).await,
        LinkFrame::Data(DataFrame::MacCapabilities(_))
    ));
    let LinkFrame::Data(DataFrame::CallCentral { request, .. }) = read_frame(&mut peer).await
    else {
        panic!("the capabilities must be followed by the run registration");
    };
    assert!(matches!(*request, CentralCall::RegisterRun(_)));
    assert_eq!(*waits.borrow(), DriverWait::Busy);

    // Act: the registration's reply deadline and the first heartbeat come due together.
    fixture.clock.advance(Duration::from_secs(30)).unwrap();
    assert!(drive.as_mut().now_or_never().is_none());

    // Assert: the registration waits for its retry, but the heartbeat the driver wrote waits
    // for its pong, so the driver is busy.
    assert_eq!(
        *fixture.status.borrow(),
        LinkStatus::RegistrationFailed {
            reason: RegistrationFailure::TimedOut
        }
    );
    assert_eq!(read_frame(&mut peer).await, LinkFrame::Ping);
    assert_eq!(*waits.borrow(), DriverWait::Busy);

    // Act: Central answers the heartbeat.
    peer.send(Message::Text("pong".into())).await.unwrap();
    assert!(drive.as_mut().now_or_never().is_none());

    // Assert: with no heartbeat waiting, the driver is parked on its registration's retry.
    assert_eq!(
        *waits.borrow(),
        DriverWait::RegistrationRetry {
            until: fixture
                .clock
                .monotonic_now()
                .after(FIRST_REGISTRATION_RETRY),
        }
    );
    shutdown_tx.send_replace(true);
    let _ = drive.await;
}

#[tokio::test]
async fn a_registered_socket_is_idle_only_while_no_heartbeat_waits_for_its_pong() {
    // Arrange: a welcomed socket whose run registration Central answers.
    let fixture = HeartbeatFixture::new();
    let (_lane, mut owner) = link_lane_channel();
    let mut driver = fresh_driver(&fixture, 1);
    let attempt = start_attempt(&mut driver, 1);
    let (_settings_tx, mut settings) = watch::channel(test_settings());
    let (shutdown_tx, mut shutdown) = watch::channel(false);
    let mut control = Control {
        settings: &mut settings,
        shutdown: &mut shutdown,
        observed: test_settings(),
    };
    let BufferedFixture {
        socket,
        peer,
        boundary,
        ..
    } = BufferedFixture::with_clock(fixture.clock.clone(), 1024).await;
    let mut peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
    let (published, waits) = watch::channel(DriverWait::Busy);
    let mut drive = Box::pin(observe_driver_waits(
        published,
        driver.drive_socket(
            socket,
            &attempt,
            &1,
            SocketAttemptTiming {
                started: elapsed_tick(0),
                writes: &boundary,
            },
            &mut control,
            &mut owner,
        ),
    ));
    send_welcome(&mut peer, &fixture, 120).await;
    assert!(drive.as_mut().now_or_never().is_none());
    assert!(matches!(
        read_frame(&mut peer).await,
        LinkFrame::Data(DataFrame::MacCapabilities(_))
    ));
    assert_eq!(*waits.borrow(), DriverWait::Busy);
    complete_registration(&mut peer).await;
    assert!(drive.as_mut().now_or_never().is_none());

    // Assert: registered, with nothing in flight, the driver is idle.
    assert_eq!(
        *fixture.status.borrow(),
        LinkStatus::Connected {
            machine_id: fixture.machine.clone()
        }
    );
    assert_eq!(*waits.borrow(), DriverWait::Idle);

    // Act: the first heartbeat comes due and is written.
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    assert!(drive.as_mut().now_or_never().is_none());

    // Assert: while the ping waits for its pong, the driver is busy.
    assert_eq!(read_frame(&mut peer).await, LinkFrame::Ping);
    assert_eq!(*waits.borrow(), DriverWait::Busy);

    // Act: Central answers the heartbeat.
    peer.send(Message::Text("pong".into())).await.unwrap();
    assert!(drive.as_mut().now_or_never().is_none());

    // Assert: idle again.
    assert_eq!(*waits.borrow(), DriverWait::Idle);
    shutdown_tx.send_replace(true);
    let _ = drive.await;
}
