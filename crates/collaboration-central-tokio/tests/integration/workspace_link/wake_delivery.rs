//! Fired wakes reach the target Mac over the real Tokio link (wakes/DEL-02).
use super::{NativeApprovalFixture, signed_clock, start_session_link_fixture};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    wake_delivery_scenarios::{
        WakeReceipt, fired_wake_is_offered_live_and_settles,
        fired_wake_waits_for_a_reconnect_within_24_hours, undelivered_wake_expires_after_24_hours,
    },
};
use std::cell::{Cell, RefCell};

async fn wake_fixture() -> Result<NativeApprovalFixture> {
    Ok(NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    })
}

async fn run(journey: impl AsyncFnOnce(&NativeApprovalFixture) -> Result<()>) -> Result<()> {
    let fixture = wake_fixture().await?;
    let observed = journey(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_offers_a_fired_wake_live_and_settles_its_delivered_receipt() -> Result<()> {
    run(async |fixture| {
        fired_wake_is_offered_live_and_settles(fixture, WakeReceipt::Delivered).await
    })
    .await
}

#[tokio::test]
async fn tokio_offers_a_fired_wake_live_and_settles_its_refused_receipt() -> Result<()> {
    run(async |fixture| fired_wake_is_offered_live_and_settles(fixture, WakeReceipt::Refused).await)
        .await
}

#[tokio::test]
async fn tokio_offers_a_queued_wake_when_the_mac_reconnects() -> Result<()> {
    run(async |fixture| fired_wake_waits_for_a_reconnect_within_24_hours(fixture).await).await
}

#[tokio::test]
async fn tokio_expires_an_undelivered_wake_after_24_hours() -> Result<()> {
    run(async |fixture| undelivered_wake_expires_after_24_hours(fixture).await).await
}
