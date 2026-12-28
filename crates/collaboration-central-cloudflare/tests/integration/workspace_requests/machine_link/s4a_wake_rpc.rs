//! A session's own S4a wake calls over the real Workerd link (wakes/DEL-02 Slice 2e-1).
use super::super::fixture::Fixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    s4a_wake_rpc_scenarios::{
        ArmedAlarmFixture, a_session_sets_its_wake_over_the_link_and_waits_until_it_fires,
        refused_and_read_wake_calls_never_publish_the_alarm,
    },
};

impl ArmedAlarmFixture for Fixture {
    async fn armed_alarm_millis(&self) -> Result<Option<i64>> {
        Ok(self.runtime().control("raw-alarm-time", &()).await?)
    }

    async fn drop_armed_alarm(&self) -> Result<()> {
        if !self
            .runtime()
            .control::<bool>("raw-drop-alarm", &())
            .await?
        {
            return Err("the Durable Object did not drop its alarm".into());
        }
        Ok(())
    }
}

#[tokio::test]
async fn workerd_session_sets_its_wake_over_the_link_and_waits_until_it_fires() -> Result<()> {
    super::run(async |fixture| {
        a_session_sets_its_wake_over_the_link_and_waits_until_it_fires(fixture).await
    })
    .await
}

/// Workerd publishes its alarm inside the commit, so a publication that ran for a refusal
/// could replace the refusal; none runs.
#[tokio::test]
async fn workerd_refused_and_read_wake_calls_never_publish_the_alarm() -> Result<()> {
    super::run(async |fixture| refused_and_read_wake_calls_never_publish_the_alarm(fixture).await)
        .await
}

#[tokio::test]
async fn workerd_recipient_reports_wait_and_sender_reads_it() -> Result<()> {
    use collaboration_central_conformance::message_wait_rpc_scenarios::recipient_reports_wait_and_sender_reads_it;
    super::run(async |fixture| recipient_reports_wait_and_sender_reads_it(fixture).await).await
}
