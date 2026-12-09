//! The shared workspace-capability ticket scenario on the real Worker (`sessions/DEL-23`): the
//! test bundle's custody routes provision and revoke the signing key inside the organization's
//! Durable Object; everything else runs over the real person and machine links.
use super::person_link_edges::{WorkerdEdgeHost, with_host};
use super::support::ORG;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        TicketAuthorityHost, check_workspace_capability_ticket_fences_and_reconnect_sync,
    },
};
use collaboration_central_core::ticket_key_custody::STAGE_INTERVAL_MS;
use collaboration_central_tokio::NativeMlDsa65;
use runtime_primitives::Clock as _;
use serde_json::{Value, json};

const KEK_ID: &str = "0195c1e0-0000-7000-8000-000000000001";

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

    /// Stages the key one stage interval before the scenario's time inside the Worker, with its
    /// WebCrypto custody and KEK document, then activates it at the scenario's time.
    async fn activate_ticket_signing_key(&self) -> Result<String> {
        let now_ms = self.inner.clock.now().unix_millis();
        self.hold_custody_clocks(now_ms - STAGE_INTERVAL_MS).await?;
        let keys = format!(
            r#"[{{"kek_id":"{KEK_ID}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
            URL_SAFE_NO_PAD.encode([0x33u8; 32]),
        );
        self.custody("org", "set-kek-doc", &json!({ "kekDocJson": keys }))
            .await?;
        committed(
            self.custody("org", "sync-floor", &json!(null)).await?,
            "the KEK floor sync",
        )?;
        let staged = committed(
            self.custody("org", "stage-key", &json!({})).await?,
            "the key stage",
        )?;
        let kid = staged
            .get("kid")
            .and_then(Value::as_str)
            .ok_or("the staged key has no kid")?
            .to_owned();
        self.hold_custody_clocks(now_ms).await?;
        committed(
            self.custody("org", "activate-key", &json!({ "kid": kid }))
                .await?,
            "the key activation",
        )?;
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
}

/// A ticket for two workspaces, cut by each fence in turn, on the Worker's real links.
#[tokio::test]
async fn workerd_workspace_capability_ticket_fences_and_reconnect_sync() -> Result<()> {
    with_host(async |host| check_workspace_capability_ticket_fences_and_reconnect_sync(host).await)
        .await
}
