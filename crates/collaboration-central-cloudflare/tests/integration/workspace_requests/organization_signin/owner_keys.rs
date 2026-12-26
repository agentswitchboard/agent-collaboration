use super::{
    person_link_edges::{run_on, with_host},
    support::{Fixture, ORG},
    ticket_authority_edges::ticket_keks,
    ticket_genesis::evict_at_current_time,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        PersonLinkEdgeHost, owner_keys,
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

async fn owner_business_rows(f: &Fixture) -> [central_storage::ReadOutcome; 3] {
    [
        f.read("SELECT * FROM ticket_signing_keys ORDER BY id")
            .await,
        f.read("SELECT * FROM signin_change_records ORDER BY id")
            .await,
        f.read("SELECT * FROM runtime_request_log ORDER BY request_id")
            .await,
    ]
}

#[tokio::test]
async fn workerd_owner_checks_passkey_before_cold_ledger_sync() -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        // Allow the stamp to commit while automatic genesis staging is unavailable.
        host.custody("ledger", "set-ledger-unavailable", &json!(true))
            .await?;
        host.stamp_organization().await?;
        host.inner.floors().await;
        host.custody("ledger", "set-unavailable", &json!(true))
            .await?;
        host.custody("ledger", "set-ledger-unavailable", &json!(false))
            .await?;
        evict_at_current_time(host).await?;
        let before = owner_business_rows(&host.inner).await;
        if !before[0].rows.is_empty() {
            return Err("automatic staging ran before the outage scenario".into());
        }
        let now = host.inner.clock_time();
        let kid = "019f0000-0000-7000-8000-00000000d299";
        for operation in ["stage", "activate", "retire", "revoke"] {
            let request = owner_keys::write(now, operation, (operation != "stage").then_some(kid))?;
            let refused = json!({"kind":"answered","reply":{
                "call":"organizationTicketSigningKeys","envelope":{"target":ORG,"body":{
                    "result":"refused","reason":{"kind":"freshPasskeyRequired","withinSeconds":60}
                }}
            }});
            for age in [None, Some(61)] {
                owner_keys::expect_web_owner_result(host, age, request.clone(), refused.clone())
                    .await?;
                if owner_business_rows(&host.inner).await != before {
                    return Err(format!("{operation} changed business rows without step-up").into());
                }
            }
            owner_keys::expect_web_owner_result(
                host,
                Some(0),
                request,
                json!({"kind":"refused","reason":{"kind":"centralFault"}}),
            )
            .await?;
            if owner_business_rows(&host.inner).await != before {
                return Err(
                    format!("{operation} changed business rows during ledger outage").into(),
                );
            }
        }
        host.custody("ledger", "set-unavailable", &json!(false))
            .await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn workerd_evicts_central_immediately_after_a_refused_call() -> Result<()> {
    let mut failures = Vec::new();

    // 1. One refused call to the key ledger (503 during automatic genesis staging).
    let ledger_outcome = run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        host.custody("ledger", "set-ledger-unavailable", &json!(true))
            .await?;
        host.stamp_organization().await?;
        let refused_calls: u32 =
            serde_json::from_value(host.custody("ledger", "refused-calls", &json!({})).await?)?;
        if refused_calls < 1 {
            return Err(format!("expected refused ledger call, got {refused_calls}").into());
        }
        host.custody("ledger", "set-ledger-unavailable", &json!(false))
            .await?;
        evict_at_current_time(host).await
    })
    .await;
    if let Err(err) = ledger_outcome {
        failures.push(format!("ledger_refused: {err}"));
    }

    // 2. One refused call to a workspace store (HTTP 503 via cloudflare_transport::object_exchange).
    // The store refuses before it reads the request. An answer left open is freed only when the
    // garbage collector runs, so without the repair both cases can still pass by luck.
    let workspace_outcome = run_on(Fixture::new_evictable(&ticket_keks()).await, async |host| {
        let reply: std::result::Result<central_storage::StoreReply, central_storage::StoreFailure> =
            host.inner
                .runtime()
                .await
                .control(
                    "store-refused",
                    &json!({
                        "workspace": "019f0000-0000-7000-8000-00000000d2aa",
                        "call": {
                            "kind": "read",
                            "call": { "sql": "SELECT 1", "args": [] }
                        }
                    }),
                )
                .await?;
        if reply != Err(central_storage::StoreFailure::AnswerLost) {
            return Err(
                format!("expected AnswerLost from refused workspace store, got {reply:?}").into(),
            );
        }
        evict_at_current_time(host).await
    })
    .await;
    if let Err(err) = workspace_outcome {
        failures.push(format!("workspace_store_refused: {err}"));
    }

    if !failures.is_empty() {
        return Err(format!(
            "eviction failed after refused call(s): {}",
            failures.join("; ")
        )
        .into());
    }
    Ok(())
}
