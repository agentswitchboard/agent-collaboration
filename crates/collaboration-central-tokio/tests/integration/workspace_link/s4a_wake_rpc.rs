//! A session's own S4a wake calls over the real Tokio link (wakes/DEL-02 Slice 2e-1).
use super::super::NativeApprovalFixture;
use central_storage::AlarmPublicationFailure;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    s4a_wake_rpc_scenarios::{
        ArmedAlarmFixture, a_refused_wake_write_keeps_its_refusal,
        a_session_sets_its_wake_over_the_link_and_waits_until_it_fires,
        refused_and_read_wake_calls_never_publish_the_alarm,
    },
};

impl ArmedAlarmFixture for NativeApprovalFixture {
    async fn armed_alarm_millis(&self) -> Result<Option<i64>> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let published = owner.runtime().statement_host().published_alarm()?;
        Ok(published.map(|at| at.timestamp_millis()))
    }

    async fn drop_armed_alarm(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        owner.runtime().statement_host().drop_published_alarm();
        Ok(())
    }
}

#[tokio::test]
async fn tokio_session_sets_its_wake_over_the_link_and_waits_until_it_fires() -> Result<()> {
    super::run(async |fixture| {
        a_session_sets_its_wake_over_the_link_and_waits_until_it_fires(fixture).await
    })
    .await
}

#[tokio::test]
async fn tokio_refused_and_read_wake_calls_never_publish_the_alarm() -> Result<()> {
    super::run(async |fixture| refused_and_read_wake_calls_never_publish_the_alarm(fixture).await)
        .await
}

/// The refusal is answered even with the next alarm publication armed to fail, and the
/// publisher never ran.
#[tokio::test]
async fn tokio_refused_wake_write_is_answered_when_alarm_publication_would_fail() -> Result<()> {
    super::run(async |fixture| {
        let owner = fixture
            .link
            .host
            .central(&fixture.link.organization_id)
            .await?;
        let store = owner.runtime().statement_host();
        a_refused_wake_write_keeps_its_refusal(fixture, async || {
            store.fail_next_alarm_publication(AlarmPublicationFailure::NoLaterGridMark);
            Ok(())
        })
        .await?;
        let failures = store.take_alarm_publication_failures();
        if !failures.is_empty() {
            return Err(format!("the refused write ran the alarm publisher: {failures:?}").into());
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn tokio_recipient_reports_wait_and_sender_reads_it() -> Result<()> {
    use collaboration_central_conformance::message_wait_rpc_scenarios::recipient_reports_wait_and_sender_reads_it;
    super::run(async |fixture| recipient_reports_wait_and_sender_reads_it(fixture).await).await
}
