//! Proofs 2, 3, 4 (post-commit replay), 5, and `EXPLAIN QUERY PLAN` on the Tokio host.

use std::cell::{Cell, RefCell};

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

use super::{NativeApprovalFixture, RaceFixture, signed_clock, start_session_link_fixture};

async fn fresh_link() -> Result<NativeApprovalFixture> {
    Ok(NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    })
}

#[tokio::test]
async fn tokio_uncapped_1000_open_requests_lifecycle_and_paging() -> Result<()> {
    let link = fresh_link().await?;
    let observed = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(link.link.signin_socket.clone())
            .build()?;
        let fixture = RaceFixture {
            link: &link,
            client,
            pause: RefCell::default(),
        };
        uncapped_1000_open_requests_lifecycle_and_paging(&fixture).await
    }
    .await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_killed_between_commit_and_answer_replays_same_end() -> Result<()> {
    let link = fresh_link().await?;
    let observed = killed_between_commit_and_answer_replays_same_end(&link).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss() -> Result<()> {
    let link = fresh_link().await?;
    let observed = reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss(&link).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_session_end_1000_live_link_delivers_all_once() -> Result<()> {
    let link = fresh_link().await?;
    let observed = session_end_1000_live_link_delivers_all_once(&link).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_full_link_retries_authority_read_after_one_second() -> Result<()> {
    let link = fresh_link().await?;
    let runtime = link.link.host.central(&link.link.organization_id).await?;
    let observed = full_link_retries_authority_read_after_one_second(&link, || async {
        runtime.fail_machine_restore_after(0, central_storage::StoreFailure::Unavailable);
        Ok(())
    })
    .await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_paged_settlement_query_plans() -> Result<()> {
    let link = fresh_link().await?;
    let observed = verify_paged_settlement_query_plans(&link, "tokio").await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_run_end_1000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_run_end_scale(&link, "tokio", 1_000, false).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_run_end_5000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_run_end_scale(&link, "tokio", 5_000, false).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_run_end_100_one_mb() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_run_end_scale(&link, "tokio", 100, true).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_session_end_1000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_session_end_scale(&link, "tokio", 1_000).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_session_end_1000_small_with_capabilities() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_session_end_scale_with_capabilities(&link, "tokio", 1_000).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_session_end_5000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_session_end_scale(&link, "tokio", 5_000).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_enrollment_end_1000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_enrollment_end_scale(&link, "tokio", 1_000).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_enrollment_end_5000_small() -> Result<()> {
    let link = fresh_link().await?;
    let observed = measure_enrollment_end_scale(&link, "tokio", 5_000).await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_concurrent_wait_1000() -> Result<()> {
    let link = fresh_link().await?;
    let observed = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(link.link.signin_socket.clone())
            .build()?;
        let fixture = RaceFixture {
            link: &link,
            client,
            pause: RefCell::default(),
        };
        measure_run_end_with_concurrent_calls(&fixture, "tokio", 1_000).await
    }
    .await;
    link.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_measure_concurrent_wait_5000() -> Result<()> {
    let link = fresh_link().await?;
    let observed = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(link.link.signin_socket.clone())
            .build()?;
        let fixture = RaceFixture {
            link: &link,
            client,
            pause: RefCell::default(),
        };
        measure_run_end_with_concurrent_calls(&fixture, "tokio", 5_000).await
    }
    .await;
    link.link.close().await?;
    observed
}
