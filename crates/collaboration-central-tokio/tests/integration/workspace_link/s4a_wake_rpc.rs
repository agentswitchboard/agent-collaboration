//! A session's own S4a wake calls over the real Tokio link (wakes/DEL-02 Slice 2e-1).
use super::super::NativeApprovalFixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    s4a_wake_rpc_scenarios::{
        ArmedAlarmFixture, a_session_sets_its_wake_over_the_link_and_waits_until_it_fires,
    },
};

impl ArmedAlarmFixture for NativeApprovalFixture {
    async fn armed_alarm_millis(&self) -> Result<Option<i64>> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let published = owner.runtime().statement_host().published_alarm()?;
        Ok(published.map(|at| at.timestamp_millis()))
    }
}

#[tokio::test]
async fn tokio_session_sets_its_wake_over_the_link_and_waits_until_it_fires() -> Result<()> {
    super::run(async |fixture| {
        a_session_sets_its_wake_over_the_link_and_waits_until_it_fires(fixture).await
    })
    .await
}
