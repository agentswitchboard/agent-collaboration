//! A capabilities announcement, written once the socket's run is registered, that ends
//! partway through its write: the socket is discarded with only its first byte crossed,
//! and a replacement socket registers and announces again.

use super::{
    BufferedFixture, Control, DriverSettings, FutureExt, HeartbeatFixture, Interrupted,
    LinkLaneEvent, Ordering, ProbedSocket, ReadyLinkLane, Role, RuntimeClock, SocketAttemptTiming,
    SocketProbe, WebSocketStream, complete_registration, elapsed_tick, expect_capabilities,
    expect_discarded_tail, fresh_driver, link_frame_write_deadline, link_lane_channel,
    send_welcome, start_attempt, test_settings, watch,
};
use crate::link_policy::LinkStatus;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::Context,
};

/// Records the first status the driver publishes after `arm`. The status watch keeps only
/// its latest value, and a status published and replaced within one driver poll never
/// shows in it; the watch wakes a waiting receiver as each publication is written, so this
/// receiver's waker reads the publication itself.
pub(super) struct StatusPublications {
    recorder: Arc<StatusRecorder>,
    waiting: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

struct StatusRecorder {
    status: watch::Receiver<LinkStatus>,
    published: Mutex<Vec<LinkStatus>>,
}

impl futures_util::task::ArcWake for StatusRecorder {
    fn wake_by_ref(recorder: &Arc<Self>) {
        let published = recorder.status.borrow().clone();
        recorder.published.lock().unwrap().push(published);
    }
}

impl StatusPublications {
    pub(super) fn watch(status: &watch::Sender<LinkStatus>) -> Self {
        Self {
            recorder: Arc::new(StatusRecorder {
                status: status.subscribe(),
                published: Mutex::default(),
            }),
            waiting: None,
        }
    }

    pub(super) fn arm(&mut self) {
        let mut status = self.recorder.status.clone();
        status.borrow_and_update();
        let mut waiting: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            let _ = status.changed().await;
        });
        let waker = futures_util::task::waker(self.recorder.clone());
        assert!(
            waiting
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        self.waiting = Some(waiting);
    }

    pub(super) fn first(&self) -> Option<LinkStatus> {
        self.recorder.published.lock().unwrap().first().cloned()
    }
}

#[derive(Clone, Copy, Debug)]
enum AnnouncementEnd {
    Timeout,
    SettingsChanged,
    Shutdown,
}

#[tokio::test]
async fn partial_announcement_is_discarded_after_timeout() {
    check_announcement_ending(AnnouncementEnd::Timeout).await;
}

#[tokio::test]
async fn partial_announcement_is_discarded_after_settings_change() {
    check_announcement_ending(AnnouncementEnd::SettingsChanged).await;
}

#[tokio::test]
async fn partial_announcement_is_discarded_after_shutdown() {
    check_announcement_ending(AnnouncementEnd::Shutdown).await;
}

async fn check_announcement_ending(ending: AnnouncementEnd) {
    let fixture = HeartbeatFixture::new();
    let mut driver = fresh_driver(&fixture, 1);
    let attempt = start_attempt(&mut driver, 1);
    let (settings_sender, mut settings) = watch::channel(test_settings());
    let (shutdown_sender, mut shutdown) = watch::channel(false);
    let mut control = Control {
        settings: &mut settings,
        shutdown: &mut shutdown,
        observed: test_settings(),
    };
    let (lane, mut lane_owner) = link_lane_channel();
    let transport = BufferedFixture::with_clock(fixture.clock.clone(), 1024).await;
    let probe = SocketProbe::default();
    let mut peer = WebSocketStream::from_raw_socket(transport.peer, Role::Server, None).await;
    let mut drive = Box::pin(driver.drive_socket(
        ProbedSocket {
            socket: transport.socket,
            clock: &fixture.clock,
            boundary: &transport.boundary,
            probe: &probe,
        },
        &attempt,
        &1,
        SocketAttemptTiming {
            started: elapsed_tick(0),
            writes: &transport.boundary,
        },
        &mut control,
        &mut lane_owner,
    ));
    send_welcome(&mut peer, &fixture, 120).await;
    assert!(drive.as_mut().now_or_never().is_none());
    assert!(matches!(lane.next_event().now_or_never(),
        Some(Some(LinkLaneEvent::ConnectionAdmitted(admitted))) if admitted.connection == attempt
    ));
    // The capabilities wait for the registered run: block their write at its first byte.
    complete_registration(&mut peer).await;
    transport.remaining.store(1, Ordering::Relaxed);
    transport.crossed.store(0, Ordering::Relaxed);
    assert!(drive.as_mut().now_or_never().is_none());
    assert_eq!(transport.crossed.load(Ordering::Relaxed), 1);
    assert!(lane.watch_registered().borrow().is_some());
    assert_eq!(
        *fixture.status.borrow(),
        LinkStatus::Registering,
        "a registered socket is not connected until its announcement is written"
    );
    let mut publications = StatusPublications::watch(&fixture.status);
    publications.arm();

    match ending {
        AnnouncementEnd::Timeout => fixture
            .clock
            .advance(
                link_frame_write_deadline(elapsed_tick(0))
                    .saturating_duration_since(elapsed_tick(0)),
            )
            .unwrap(),
        AnnouncementEnd::SettingsChanged => {
            settings_sender.send_replace(DriverSettings {
                binding: Some(2),
                ..test_settings()
            });
        }
        AnnouncementEnd::Shutdown => {
            shutdown_sender.send_replace(true);
        }
    }
    // Teardown must still discard after the old writer becomes writable.
    transport.remaining.store(1024, Ordering::Relaxed);
    let result = drive.as_mut().now_or_never().unwrap();
    drop(drive);
    assert!(
        matches!(
            (ending, result),
            (AnnouncementEnd::Timeout, Ok(()))
                | (
                    AnnouncementEnd::SettingsChanged,
                    Err(Interrupted::SettingsChanged)
                )
                | (AnnouncementEnd::Shutdown, Err(Interrupted::Stopped))
        ),
        "unexpected attempt result for {ending:?}"
    );
    let first = publications.first();
    assert!(
        first
            .as_ref()
            .is_some_and(|status| !matches!(status, LinkStatus::Connected { .. })),
        "a socket whose announcement failed is never published Connected ({ending:?}): {first:?}"
    );
    assert!(lane.watch_admitted().borrow().is_none());
    assert!(lane.watch_registered().borrow().is_none());
    assert_eq!(
        lane.next_event().now_or_never(),
        Some(Some(LinkLaneEvent::ConnectionNotAdmitted {
            connection: attempt.clone()
        })),
        "the admitted socket is withdrawn for {ending:?}"
    );
    assert!(transport.boundary.must_discard());
    expect_discarded_tail(peer, &probe).await;

    let binding = if matches!(ending, AnnouncementEnd::SettingsChanged) {
        2
    } else {
        1
    };
    if matches!(ending, AnnouncementEnd::Timeout) {
        let retry = driver.client.next_deadline().unwrap();
        fixture
            .clock
            .advance(retry.saturating_duration_since(fixture.clock.monotonic_now()))
            .unwrap();
    } else {
        driver = fresh_driver(&fixture, binding);
    }
    // Shutdown ends the old driver. Exercise a fresh owner in that case.
    let (lane, mut lane_owner) = if matches!(ending, AnnouncementEnd::Shutdown) {
        link_lane_channel()
    } else {
        (lane, lane_owner)
    };
    let replacement = start_attempt(&mut driver, binding);
    assert_ne!(replacement, attempt);
    let transport = BufferedFixture::with_clock(fixture.clock.clone(), 1).await;
    let observed = DriverSettings {
        binding: Some(binding),
        ..test_settings()
    };
    let (_settings_sender, mut settings) = watch::channel(observed.clone());
    let (shutdown_sender, mut shutdown) = watch::channel(false);
    let mut control = Control {
        settings: &mut settings,
        shutdown: &mut shutdown,
        observed,
    };
    let mut peer = WebSocketStream::from_raw_socket(transport.peer, Role::Server, None).await;
    let mut drive = Box::pin(driver.drive_socket(
        transport.socket,
        &replacement,
        &binding,
        SocketAttemptTiming {
            started: fixture.clock.monotonic_now(),
            writes: &transport.boundary,
        },
        &mut control,
        &mut lane_owner,
    ));
    send_welcome(&mut peer, &fixture, 120).await;
    assert!(drive.as_mut().now_or_never().is_none());
    assert_eq!(
        transport.crossed.load(Ordering::Relaxed),
        1,
        "the replacement's registration write is held at its first byte"
    );
    transport.remaining.store(1024, Ordering::Relaxed);
    assert!(drive.as_mut().now_or_never().is_none());
    complete_registration(&mut peer).await;
    assert!(drive.as_mut().now_or_never().is_none());
    expect_capabilities(&mut peer).await;
    assert!(matches!(lane.next_event().now_or_never(),
        Some(Some(LinkLaneEvent::ConnectionAdmitted(admitted))) if admitted.connection == replacement
    ));
    shutdown_sender.send_replace(true);
    assert!(matches!(drive.await, Err(Interrupted::Stopped)));
}
