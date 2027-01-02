#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use collaboration_central_conformance::{
    ConformanceResult as Result, s4b_schedule_rpc_scenarios::*,
};

#[tokio::test]
async fn workerd_schedule_commands_respect_proof_visibility_and_pages() -> Result<()> {
    super::run(async |fixture| schedule_commands_respect_proof_visibility_and_pages(fixture).await)
        .await
}

#[tokio::test]
async fn workerd_schedule_run_finishes() -> Result<()> {
    super::run(async |fixture| accepted_run_settles(fixture, RunEnd::Finished).await).await
}

#[tokio::test]
async fn workerd_schedule_run_fails() -> Result<()> {
    super::run(async |fixture| accepted_run_settles(fixture, RunEnd::Failed).await).await
}

#[tokio::test]
async fn workerd_schedule_run_times_out() -> Result<()> {
    super::run(async |fixture| accepted_run_settles(fixture, RunEnd::TimedOut).await).await
}

#[tokio::test]
async fn workerd_schedule_run_retries_three_times() -> Result<()> {
    super::run(async |fixture| rejected_start_retries_at_three_marks(fixture).await).await
}

#[tokio::test]
async fn workerd_schedule_offline_run_retries_and_overlaps() -> Result<()> {
    super::run(async |fixture| offline_runs_retry_and_overlaps_page_back(fixture).await).await
}

#[tokio::test]
async fn workerd_schedule_running_turn_blocks_overlap() -> Result<()> {
    super::run(async |fixture| overlapping_running_schedule_records_a_miss(fixture).await).await
}

#[tokio::test]
async fn workerd_schedule_lost_start_reply_recovers_same_attempt() -> Result<()> {
    super::run(async |fixture| lost_start_reply_reoffers_the_same_attempt(fixture).await).await
}

#[tokio::test]
async fn workerd_schedule_mark_reached_late_starts_once_its_mac_is_back() -> Result<()> {
    super::run(async |fixture| a_mark_reached_late_starts_once_its_mac_is_back(fixture).await).await
}

#[tokio::test]
async fn workerd_schedule_full_capacity_retries_at_the_next_grid_mark() -> Result<()> {
    super::run(async |fixture| capacity_refusal_retries_on_next_mark(fixture).await).await
}

use super::Fixture;
use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
use reqwest_websocket::{RequestBuilderExt, WebSocket};

async fn extra_schedule_socket(fixture: &Fixture) -> Result<WebSocket> {
    let url = format!(
        "{}/test/raw-schedule-socket/{}",
        fixture.host.public_origin(),
        fixture.organization.as_str()
    );
    Ok(fixture
        .client
        .get(url)
        .bearer_auth(fixture.refresh().await?)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?)
}

async fn configure_sockets(fixture: &Fixture, count: usize) -> Result<bool> {
    let layout: Vec<(bool, bool, bool)> = fixture
        .runtime()
        .control(
            "raw-schedule-socket-layout",
            &(fixture.target()?.machine_id, count),
        )
        .await?;
    if layout.len() != count
        || layout.iter().filter(|(extra, _, _)| !extra).count() != 1
        || layout
            .iter()
            .enumerate()
            .any(|(index, (_, open, capable))| !open || *capable != (index != 0))
    {
        return Err(format!("unexpected (extra, open, capable) socket order: {layout:?}").into());
    }
    Ok(layout[0].0)
}

#[tokio::test]
async fn workerd_schedule_dispatch_skips_the_first_open_incapable_socket() -> Result<()> {
    super::run(async |fixture| {
        unique_schedule_socket_finishes(fixture, async |original| {
            let peer = extra_schedule_socket(fixture).await?;
            Ok(if configure_sockets(fixture, 2).await? {
                [peer, original]
            } else {
                [original, peer]
            })
        })
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_schedule_dispatch_defers_when_two_open_sockets_are_capable() -> Result<()> {
    super::run(async |fixture| {
        ambiguous_schedule_sockets_retry(fixture, async || {
            let first = extra_schedule_socket(fixture).await?;
            let second = extra_schedule_socket(fixture).await?;
            configure_sockets(fixture, 3).await?;
            Ok([first, second])
        })
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_schedule_fresh_child_spends_only_a_live_parents_grant() -> Result<()> {
    use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
    use reqwest_websocket::RequestBuilderExt;
    super::run(async |fixture| {
        let socket = fixture
            .client
            .get(fixture.link_url(fixture.organization.as_str()))
            .bearer_auth(fixture.refresh().await?)
            .header(central_link_protocol::MAC_VOCABULARY_HEADER, "9")
            .upgrade()
            .send()
            .await?
            .into_websocket()
            .await?;
        fresh_session_grants(fixture, socket).await
    })
    .await
}

#[tokio::test]
async fn workerd_damaged_reconnect_keeps_link_and_healthy_catch_up() -> Result<()> {
    super::run(async |fixture| damaged_reconnect_candidate(fixture).await).await
}
