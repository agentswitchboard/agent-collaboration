//! A session's own S4a wake calls over the real Workerd link (wakes/DEL-02 Slice 2e-1).
use super::super::fixture::Fixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    s4a_wake_rpc_scenarios::{
        ArmedAlarmFixture, a_session_sets_its_wake_over_the_link_and_waits_until_it_fires,
    },
};

impl ArmedAlarmFixture for Fixture {
    async fn armed_alarm_millis(&self) -> Result<Option<i64>> {
        Ok(self.runtime().control("raw-alarm-time", &()).await?)
    }
}

#[tokio::test]
async fn workerd_session_sets_its_wake_over_the_link_and_waits_until_it_fires() -> Result<()> {
    super::run(async |fixture| {
        a_session_sets_its_wake_over_the_link_and_waits_until_it_fires(fixture).await
    })
    .await
}
