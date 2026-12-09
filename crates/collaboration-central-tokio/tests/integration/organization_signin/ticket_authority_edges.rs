//! The shared workspace-capability ticket scenario on the native host (`sessions/DEL-23`): the
//! host's custody provisions and revokes the signing key; everything else runs over the real
//! person and machine links.
use super::person_link_edges::{NativeEdgeHost, with_host};
use super::support::{A, Result};
use collaboration_central_conformance::signin_fixtures::person_link::{
    TicketAuthorityHost, check_workspace_capability_ticket_fences_and_reconnect_sync,
};
use collaboration_central_core::ticket_key_custody::{
    STAGE_INTERVAL_MS, TicketKeyOwnerCache, activate_ticket_signing_key, revoke_ticket_signing_key,
    stage_ticket_signing_key,
};
use collaboration_central_core::ticket_key_envelope::KekDocument;
use collaboration_central_tokio::{NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, SyncTime};

/// A clock pinned at one instant, for one custody step.
#[derive(Clone, Copy)]
struct PinnedClock(i64);

impl Clock for PinnedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0)
    }
}

impl TicketAuthorityHost for NativeEdgeHost {
    type Verifier = NativeMlDsa65;

    fn verifier(&self) -> &Self::Verifier {
        &NativeMlDsa65
    }

    /// Stages the key one stage interval before the scenario's time, through the host's own
    /// store, ledger and KEK document, then activates it at the scenario's time.
    async fn activate_ticket_signing_key(&self) -> Result<String> {
        let keys = kek_document()?;
        self.inner.host.install_ticket_key_document(kek_document()?);
        let runtime = self.inner.runtime(A).await?;
        let store = runtime.runtime().statement_host();
        let organization: OrganizationId = A.to_owned().try_into()?;
        let now_ms = self.inner.clock_time() * 1000;
        let staged_at = PinnedClock(now_ms - STAGE_INTERVAL_MS);
        let staged = stage_ticket_signing_key(
            store,
            self.inner.host.fixture_kek_ledger().as_ref(),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keys,
            &organization,
            &staged_at,
            &ClockIds::new(staged_at),
        )
        .await?;
        let activated_at = PinnedClock(now_ms);
        activate_ticket_signing_key(
            store,
            &organization,
            &staged.kid,
            &activated_at,
            &ClockIds::new(activated_at),
        )
        .await?;
        Ok(staged.kid)
    }

    async fn revoke_ticket_signing_key(&self, kid: &str) -> Result<()> {
        let runtime = self.inner.runtime(A).await?;
        let revoked_at = PinnedClock(self.inner.clock_time() * 1000);
        revoke_ticket_signing_key(
            runtime.runtime().statement_host(),
            None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>,
            &A.to_owned().try_into()?,
            kid,
            &revoked_at,
            &ClockIds::new(revoked_at),
        )
        .await?;
        Ok(())
    }
}

fn kek_document() -> Result<KekDocument> {
    use base64::Engine as _;
    let raw = format!(
        r#"[{{"kek_id":"0195c1e0-0000-7000-8000-000000000001","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    );
    Ok(KekDocument::parse_json(&raw)?)
}

/// A ticket for two workspaces, cut by each fence in turn, on the native host's real links.
#[tokio::test]
async fn native_workspace_capability_ticket_fences_and_reconnect_sync() -> Result {
    with_host(async |host| check_workspace_capability_ticket_fences_and_reconnect_sync(host).await)
        .await
}
