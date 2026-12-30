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
    let retry = await_retry(&registration.calls, Some(&current), &mut titles, &stopped);
    tokio::pin!(retry);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    fixture.clock.advance(Duration::from_secs(600)).unwrap();
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    fixture.disconnect();
    fixture.connect();
    assert!(matches!(
        retry.as_mut().poll(&mut cx),
        std::task::Poll::Ready(Ok(()))
    ));
}
