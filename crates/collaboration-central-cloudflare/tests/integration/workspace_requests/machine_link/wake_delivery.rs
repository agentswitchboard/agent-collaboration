//! Fired wakes reach the target Mac over the real Workerd link (wakes/DEL-02).
use super::fixture::Fixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    wake_delivery_scenarios::{
        WakeReceipt, fired_wake_is_offered_live_and_settles,
        fired_wake_waits_for_a_reconnect_within_24_hours, undelivered_wake_expires_after_24_hours,
    },
};

async fn run(journey: impl AsyncFnOnce(&Fixture) -> Result<()>) -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = journey(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_offers_a_fired_wake_live_and_settles_its_delivered_receipt() -> Result<()> {
    run(async |fixture| {
        fired_wake_is_offered_live_and_settles(fixture, WakeReceipt::Delivered).await
    })
    .await
}

#[tokio::test]
async fn workerd_offers_a_fired_wake_live_and_settles_its_refused_receipt() -> Result<()> {
    run(async |fixture| fired_wake_is_offered_live_and_settles(fixture, WakeReceipt::Refused).await)
        .await
}

#[tokio::test]
async fn workerd_offers_a_queued_wake_when_the_mac_reconnects() -> Result<()> {
    run(async |fixture| fired_wake_waits_for_a_reconnect_within_24_hours(fixture).await).await
}

#[tokio::test]
async fn workerd_expires_an_undelivered_wake_after_24_hours() -> Result<()> {
    run(async |fixture| undelivered_wake_expires_after_24_hours(fixture).await).await
}
