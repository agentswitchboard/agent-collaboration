//! The shared workspace-capability ticket scenarios on the real Worker (`sessions/DEL-23`): the
//! test bundle's custody routes provision, rotate and revoke the signing key inside the
//! organization's Durable Object, its controls hold a session after its snapshot or hold the
//! post-commit wake, and the Worker host evicts the object under open sockets; everything else
//! runs over the real person and machine links.
use super::person_link_edges::{WorkerdEdgeHost, WorkerdHold, run_on, with_host};
use super::support::{Fixture, ORG};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        ColdTicketAuthorityHost, TicketAuthorityHost,
        check_cold_central_closes_open_feeds_and_a_resync_restores_them,
        check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held,
        check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds,
        check_workspace_capability_ticket_fences_and_reconnect_sync,
    },
};
use collaboration_central_core::ticket_key_custody::STAGE_INTERVAL_MS;
use collaboration_central_tokio::NativeMlDsa65;
use runtime_primitives::Clock as _;
use serde_json::{Value, json};

const KEK_ID: &str = "0195c1e0-0000-7000-8000-000000000001";
/// The central point a ticket authority session holds at after its snapshot.
const AFTER_TICKET_FEED_SNAPSHOT: &str = "afterTicketFeedSnapshot";

/// The scenario's KEK document: one write KEK.
fn ticket_keks() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    )
}

/// As [`with_host`], on a bridge that can evict the organization's object, with the KEK
/// document bound as the Worker's secret so it outlives the eviction.
async fn with_evictable_host(
    check: impl AsyncFnOnce(&WorkerdEdgeHost) -> Result<()>,
) -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, check).await
}

impl WorkerdEdgeHost {
    /// One custody route on the organization's object (`org`) or the KEK ledger (`ledger`).
    async fn custody(&self, scope: &str, op: &str, body: &Value) -> Result<Value> {
        let target = match scope {
            "org" => format!("org/{ORG}"),
            _ => "ledger".to_owned(),
        };
        let response = self
            .public_client
            .post(format!(
                "{}/test-support/ticket-custody/{target}/{op}",
                self.inner.host.public_origin()
            ))
            .json(body)
            .send()
            .await?;
        if response.status() != 200 {
            return Err(format!("custody {scope}/{op}: HTTP {}", response.status()).into());
        }
        Ok(response.json().await?)
    }

    /// Holds both the organization's and the ledger's clocks at `unix_millis`.
    async fn hold_custody_clocks(&self, unix_millis: i64) -> Result<()> {
        let body = json!({ "unixMillis": unix_millis });
        self.custody("ledger", "set-clock", &body).await?;
        self.custody("org", "set-clock", &body).await?;
        Ok(())
    }

    fn now_ms(&self) -> i64 {
        self.inner.clock.now().unix_millis()
    }

    /// One workspace control that answers `true` once applied.
    async fn feed_control(&self, operation: &str) -> Result<()> {
        if !self
            .inner
            .runtime()
            .await
            .control::<bool>(operation, &())
            .await?
        {
            return Err(format!("the Worker did not apply {operation}").into());
        }
        Ok(())
    }
}

fn committed(outcome: Value, step: &str) -> Result<Value> {
    outcome
        .get("Ok")
        .cloned()
        .ok_or_else(|| format!("{step} was not committed: {outcome}").into())
}

impl TicketAuthorityHost for WorkerdEdgeHost {
    type Verifier = NativeMlDsa65;

    fn verifier(&self) -> &Self::Verifier {
        &NativeMlDsa65
    }

    /// Installs the KEK document and its floor, stages the key one stage interval before the
    /// scenario's time inside the Worker, then activates it at the scenario's time.
    async fn activate_ticket_signing_key(&self) -> Result<String> {
        self.custody(
            "org",
            "set-kek-doc",
            &json!({ "kekDocJson": ticket_keks() }),
        )
        .await?;
        self.hold_custody_clocks(self.now_ms() - STAGE_INTERVAL_MS)
            .await?;
        committed(
            self.custody("org", "sync-floor", &json!(null)).await?,
            "the KEK floor sync",
        )?;
        let kid = self.stage_ticket_signing_key().await?;
        self.activate_staged_ticket_signing_key(&kid).await?;
        Ok(kid)
    }

    async fn revoke_ticket_signing_key(&self, kid: &str) -> Result<()> {
        committed(
            self.custody("org", "revoke-key", &json!({ "kid": kid }))
                .await?,
            "the key revocation",
        )?;
        Ok(())
    }

    async fn stage_ticket_signing_key(&self) -> Result<String> {
        let now_ms = self.now_ms();
        self.hold_custody_clocks(now_ms - STAGE_INTERVAL_MS).await?;
        let staged = committed(
            self.custody("org", "stage-key", &json!({})).await?,
            "the key stage",
        )?;
        self.hold_custody_clocks(now_ms).await?;
        Ok(staged
            .get("kid")
            .and_then(Value::as_str)
            .ok_or("the staged key has no kid")?
            .to_owned())
    }

    async fn activate_staged_ticket_signing_key(&self, kid: &str) -> Result<()> {
        self.hold_custody_clocks(self.now_ms()).await?;
        committed(
            self.custody("org", "activate-key", &json!({ "kid": kid }))
                .await?,
            "the key activation",
        )?;
        Ok(())
    }

    async fn retire_ticket_signing_key(&self, kid: &str, retired_at_ms: i64) -> Result<()> {
        self.hold_custody_clocks(retired_at_ms).await?;
        let retired = self
            .custody("org", "retire-key", &json!({ "kid": kid }))
            .await;
        self.hold_custody_clocks(self.now_ms()).await?;
        committed(retired?, "the key retirement")?;
        Ok(())
    }

    async fn wake_ticket_feeds(&self) -> Result<()> {
        self.feed_control("wake-ticket-feeds").await
    }

    async fn hold_ticket_feed_wakes(&self) -> Result<()> {
        self.feed_control("hold-ticket-feed-wakes").await
    }

    async fn release_ticket_feed_wakes(&self) -> Result<()> {
        self.feed_control("release-ticket-feed-wakes").await
    }

    async fn hold_ticket_feed_after_snapshot(&self) -> Result<WorkerdHold> {
        let runtime = self.inner.runtime().await;
        if !runtime
            .control::<bool>("hold-central", &AFTER_TICKET_FEED_SNAPSHOT)
            .await?
        {
            return Err("the ticket feed snapshot hold was not armed".into());
        }
        Ok(WorkerdHold(runtime, AFTER_TICKET_FEED_SNAPSHOT))
    }
}

impl ColdTicketAuthorityHost for WorkerdEdgeHost {
    async fn evict_central(&self) -> Result<()> {
        self.inner
            .host
            .c2_evict(&self.inner.org)
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// A ticket for two workspaces, cut by each fence in turn, on the Worker's real links.
#[tokio::test]
async fn workerd_workspace_capability_ticket_fences_and_reconnect_sync() -> Result<()> {
    with_host(async |host| check_workspace_capability_ticket_fences_and_reconnect_sync(host).await)
        .await
}

/// A change committed between a session's snapshot and its `Ready`, with its wake held, on the
/// Worker's Router and daemon feeds.
#[tokio::test]
async fn workerd_ticket_authority_catch_up_carries_a_change_whose_wake_is_held() -> Result<()> {
    with_host(async |host| {
        check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held(host).await
    })
    .await
}

/// Stage, grace, retirement and an emergency revocation reaching the Worker's open feeds.
#[tokio::test]
async fn workerd_ticket_authority_key_rotation_and_emergency_revocation() -> Result<()> {
    with_host(async |host| {
        check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds(host).await
    })
    .await
}

/// The organization's object evicted under open feeds, then started cold by a membership change.
#[tokio::test]
async fn workerd_ticket_authority_cold_object_closes_feeds_and_resync_restores() -> Result<()> {
    with_evictable_host(async |host| {
        check_cold_central_closes_open_feeds_and_a_resync_restores_them(host).await
    })
    .await
}
