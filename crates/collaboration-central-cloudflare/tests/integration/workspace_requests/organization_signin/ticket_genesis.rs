use super::person_link_edges::{WorkerdEdgeHost, run_on, with_host};
use super::support::Fixture;
use super::ticket_authority_edges::ticket_keks;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        ColdTicketAuthorityHost, GenesisScenario, PersonLinkEdgeHost, check_ticket_genesis,
    },
};
use serde_json::json;

#[tokio::test]
async fn workerd_genesis_snapshot_and_live_activation() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.stamp_organization().await?;
        check_ticket_genesis(host, GenesisScenario::Initialized, async || Ok(())).await
    })
    .await
}

pub(super) async fn evict_at_current_time(host: &WorkerdEdgeHost) -> Result<()> {
    host.evict_central().await?;
    // The next cold object samples the bridge, not the evicted object's clock.
    host.inner
        .host
        .set_external_time_ms(host.inner.clock_time() * 1000)
        .await?;
    Ok(())
}

#[tokio::test]
async fn workerd_genesis_cold_replay_pushes_stage_to_the_original_subscription() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.custody("ledger", "set-ledger-unavailable", &json!(true))
            .await?;
        host.stamp_organization().await?;
        host.custody("ledger", "set-ledger-unavailable", &json!(false))
            .await?;
        check_ticket_genesis(host, GenesisScenario::RepairReplay, async || {
            evict_at_current_time(host).await
        })
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_genesis_cold_activation_rehydrates_the_original_subscription() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.stamp_organization().await?;
        check_ticket_genesis(host, GenesisScenario::Initialized, async || {
            evict_at_current_time(host).await
        })
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_genesis_after_ledger_outage_stages_on_authorized_demand() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.custody("ledger", "set-ledger-unavailable", &json!(true))
            .await?;
        host.stamp_organization().await?;
        host.custody("ledger", "set-ledger-unavailable", &json!(false))
            .await?;
        check_ticket_genesis(host, GenesisScenario::AuthorizedDemand, async || Ok(())).await
    })
    .await
}

#[tokio::test]
async fn workerd_genesis_missing_provenance_survives_replay_and_demand() -> Result<()> {
    with_host(async |host| {
        host.stamp_organization().await?;
        host.custody("org", "set-kek-doc", &json!({"kekDocJson":ticket_keks()}))
            .await?;
        check_ticket_genesis(host, GenesisScenario::WithoutProvenance, async || Ok(())).await
    })
    .await
}
