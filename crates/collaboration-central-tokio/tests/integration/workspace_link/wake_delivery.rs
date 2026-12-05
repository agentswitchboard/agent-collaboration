//! Fired wakes reach the target Mac over the real Tokio link (wakes/DEL-02).
use super::{NativeApprovalFixture, signed_clock, start_session_link_fixture};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    wake_delivery_scenarios::{
        LateWakeReceipt, WakeReceipt, fired_wake_is_offered_live_and_settles,
        fired_wake_waits_for_a_reconnect_within_24_hours,
        late_wake_receipt_expires_the_wake_before_its_alarm,
        undelivered_wake_expires_after_24_hours, wake_receipt_before_its_deadline_is_recorded,
    },
};
use std::cell::{Cell, RefCell};

#[path = "d99_keep_warm_rpc.rs"]
mod d99_keep_warm_rpc;
#[path = "remote_create_rpc.rs"]
mod remote_create_rpc;
#[path = "s4a_wake_rpc.rs"]
mod s4a_wake_rpc;
#[path = "s4b_schedule_rpc.rs"]
mod s4b_schedule_rpc;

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

#[tokio::test]
async fn tokio_expires_a_wake_whose_delivered_receipt_claims_an_earlier_arrival() -> Result<()> {
    run(async |fixture| {
        late_wake_receipt_expires_the_wake_before_its_alarm(
            fixture,
            LateWakeReceipt::DeliveredArrivingBeforeDeadline,
        )
        .await
    })
    .await
}

#[tokio::test]
async fn tokio_expires_a_wake_whose_delivered_receipt_arrives_at_the_deadline() -> Result<()> {
    run(async |fixture| {
        late_wake_receipt_expires_the_wake_before_its_alarm(
            fixture,
            LateWakeReceipt::DeliveredArrivingAtDeadline,
        )
        .await
    })
    .await
}

#[tokio::test]
async fn tokio_expires_a_wake_whose_refused_receipt_arrives_late() -> Result<()> {
    run(async |fixture| {
        late_wake_receipt_expires_the_wake_before_its_alarm(fixture, LateWakeReceipt::Refused).await
    })
    .await
}

#[tokio::test]
async fn tokio_records_a_wake_receipt_just_before_its_deadline() -> Result<()> {
    run(async |fixture| wake_receipt_before_its_deadline_is_recorded(fixture).await).await
}
