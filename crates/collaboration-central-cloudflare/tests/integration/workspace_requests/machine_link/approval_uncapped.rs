//! Proofs 2, 3, 4 (post-commit replay), 5, and `EXPLAIN QUERY PLAN` on Cloudflare Durable Object.

use collaboration_central_conformance::{
    ConformanceResult as Result,
    approval_uncapped_scale_scenarios::{
        measure_enrollment_end_scale, measure_run_end_scale, measure_run_end_with_concurrent_calls,
        measure_session_end_scale, measure_session_end_scale_with_capabilities,
        verify_paged_settlement_query_plans,
    },
    approval_uncapped_scenarios::{
        full_link_retries_authority_read_after_one_second,
        killed_between_commit_and_answer_replays_same_end,
        reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss,
        session_end_1000_live_link_delivers_all_once,
        uncapped_1000_open_requests_lifecycle_and_paging,
    },
};

use super::Fixture;

#[tokio::test]
async fn cloudflare_uncapped_1000_open_requests_lifecycle_and_paging() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = uncapped_1000_open_requests_lifecycle_and_paging(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_killed_between_commit_and_answer_replays_same_end() -> Result<()> {
    let fixture = Fixture::with_persistent_production_dispatcher().await?;
    let observed = killed_between_commit_and_answer_replays_same_end(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss() -> Result<()>
{
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_session_end_1000_live_link_delivers_all_once() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = session_end_1000_live_link_delivers_all_once(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_full_link_retries_authority_read_after_one_second() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = full_link_retries_authority_read_after_one_second(&fixture, || async {
        fixture
            .runtime()
            .fail_machine_restore_after(0, central_storage::StoreFailure::Unavailable)
            .await?;
        Ok(())
    })
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_paged_settlement_query_plans() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = verify_paged_settlement_query_plans(&fixture, "cloudflare-do").await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_run_end_1000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_run_end_scale(&fixture, "cloudflare-do", 1_000, false).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_run_end_5000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_run_end_scale(&fixture, "cloudflare-do", 5_000, false).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_run_end_100_one_mb() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_run_end_scale(&fixture, "cloudflare-do", 100, true).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_session_end_1000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_session_end_scale(&fixture, "cloudflare-do", 1_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_session_end_1000_small_with_capabilities() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed =
        measure_session_end_scale_with_capabilities(&fixture, "cloudflare-do", 1_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_session_end_5000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_session_end_scale(&fixture, "cloudflare-do", 5_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_enrollment_end_1000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_enrollment_end_scale(&fixture, "cloudflare-do", 1_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_enrollment_end_5000_small() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_enrollment_end_scale(&fixture, "cloudflare-do", 5_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_concurrent_wait_1000() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_run_end_with_concurrent_calls(&fixture, "cloudflare-do", 1_000).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn cloudflare_measure_concurrent_wait_5000() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = measure_run_end_with_concurrent_calls(&fixture, "cloudflare-do", 5_000).await;
    fixture.close().await?;
    observed
}
