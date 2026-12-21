use super::{
    person_link_edges::{run_on, with_host},
    support::Fixture,
    ticket_authority_edges::ticket_keks,
    ticket_genesis::evict_at_current_time,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        PersonLinkEdgeHost,
        owner_races::{self, ActivationOrder},
    },
};
use serde_json::json;
#[tokio::test]
async fn workerd_owner_keys_cold_lifecycle() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.custody("ledger", "set-ledger-unavailable", &json!(true))
            .await?;
        host.stamp_organization().await?;
        host.custody("ledger", "set-ledger-unavailable", &json!(false))
            .await?;
        collaboration_central_conformance::signin_fixtures::person_link::owner_keys::lifecycle(
            host,
            async || evict_at_current_time(host).await,
        )
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_owner_keys_unavailable_rollback() -> Result<()> {
    with_host(async |host|{
        host.stamp_organization().await?;
        host.custody("org","set-kek-doc",&json!({"kekDocJson":ticket_keks()})).await?;
        collaboration_central_conformance::signin_fixtures::person_link::owner_keys::unavailable_rollback(host).await
    }).await
}

#[tokio::test]
async fn workerd_owner_keys_activation_owner_first() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::OwnerFirst).await
    })
    .await
}

#[tokio::test]
async fn workerd_owner_keys_activation_genesis_first() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::GenesisFirst).await
    })
    .await
}

#[tokio::test]
async fn workerd_owner_keys_activation_concurrent() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::Concurrent).await
    })
    .await
}

#[tokio::test]
async fn workerd_owner_keys_pending_stage() -> Result<()> {
    with_host(async |host| {
        host.stamp_organization().await?;
        host.custody("org", "set-kek-doc", &json!({"kekDocJson":ticket_keks()}))
            .await?;
        owner_races::pending_stage(host).await
    })
    .await
}
