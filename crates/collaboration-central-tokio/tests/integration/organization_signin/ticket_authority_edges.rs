//! The shared workspace-capability ticket scenarios on the native host (`sessions/DEL-23`): the
//! host's custody provisions, rotates and revokes the signing key, and the runtime holds a
//! session after its snapshot or holds the post-commit wake; everything else runs over the real
//! person and machine links.
use super::person_link_edges::{NativeEdgeHost, NativeHold, with_host};
use super::support::{A, Result};
use collaboration_central_conformance::signin_fixtures::person_link::{
    TicketAuthorityHost, check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held,
    check_ticket_issuance_refuses_a_scope_wider_than_one_ticket,
    check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds,
    check_workspace_capability_ticket_fences_and_reconnect_sync,
};
use collaboration_central_core::ticket_key_custody::{
    STAGE_INTERVAL_MS, TicketKeyOwnerCache, activate_ticket_signing_key, retire_ticket_signing_key,
    revoke_ticket_signing_key, stage_ticket_signing_key,
};
use collaboration_central_core::ticket_key_envelope::KekDocument;
use collaboration_central_tokio::{NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::{ClockIds, PausePoint};
use fleet_runtime_ports::{Clock, SyncTime};

/// A clock pinned at one instant, for one custody step.
#[derive(Clone, Copy)]
struct PinnedClock(i64);

impl Clock for PinnedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0)
    }
}

impl NativeEdgeHost {
    fn now_ms(&self) -> i64 {
        self.inner.clock_time() * 1000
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
        let kid = self.stage_ticket_signing_key().await?;
        self.activate_staged_ticket_signing_key(&kid).await?;
        Ok(kid)
    }

    async fn revoke_ticket_signing_key(&self, kid: &str) -> Result<()> {
        let runtime = self.inner.runtime(A).await?;
        let revoked_at = PinnedClock(self.now_ms());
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

    async fn stage_ticket_signing_key(&self) -> Result<String> {
        let keys = kek_document()?;
        self.inner.host.install_ticket_key_document(kek_document()?);
        let runtime = self.inner.runtime(A).await?;
        let organization: OrganizationId = A.to_owned().try_into()?;
        let staged_at = PinnedClock(self.now_ms() - STAGE_INTERVAL_MS);
        let staged = stage_ticket_signing_key(
            runtime.runtime().statement_host(),
            self.inner.host.fixture_fleet_registry().as_ref(),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keys,
            &organization,
            &staged_at,
            &ClockIds::new(staged_at),
        )
        .await?;
        Ok(staged.kid)
    }

    async fn activate_staged_ticket_signing_key(&self, kid: &str) -> Result<()> {
        let runtime = self.inner.runtime(A).await?;
        let activated_at = PinnedClock(self.now_ms());
        activate_ticket_signing_key(
            runtime.runtime().statement_host(),
            &A.to_owned().try_into()?,
            kid,
            &activated_at,
            &ClockIds::new(activated_at),
        )
        .await?;
        Ok(())
    }

    async fn retire_ticket_signing_key(&self, kid: &str, retired_at_ms: i64) -> Result<()> {
        let runtime = self.inner.runtime(A).await?;
        let retired_at = PinnedClock(retired_at_ms);
        retire_ticket_signing_key(
            runtime.runtime().statement_host(),
            None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>,
            &A.to_owned().try_into()?,
            kid,
            &retired_at,
            &ClockIds::new(retired_at),
        )
        .await?;
        Ok(())
    }

    async fn wake_ticket_feeds(&self) -> Result<()> {
        self.inner.runtime(A).await?.notify_revocation_feed();
        Ok(())
    }

    async fn hold_ticket_feed_wakes(&self) -> Result<()> {
        self.inner.runtime(A).await?.hold_revocation_feed_wakes();
        Ok(())
    }

    async fn release_ticket_feed_wakes(&self) -> Result<()> {
        self.inner.runtime(A).await?.release_revocation_feed_wakes();
        Ok(())
    }

    async fn hold_ticket_feed_after_snapshot(&self) -> Result<NativeHold> {
        Ok(NativeHold(
            self.inner
                .runtime(A)
                .await?
                .runtime()
                .pause_points()
                .hold_central(PausePoint::AfterTicketFeedSnapshot),
        ))
    }
}

pub(super) fn kek_document() -> Result<KekDocument> {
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

/// A change committed between a session's snapshot and its `Ready`, with its wake held, on the
/// native host's Router and daemon feeds.
#[tokio::test]
async fn native_ticket_authority_catch_up_carries_a_change_whose_wake_is_held() -> Result {
    with_host(async |host| {
        check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held(host).await
    })
    .await
}

/// 161 readable workspaces: the whole scope is refused as `WorkspaceScopeTooWide`, never
/// truncated; an explicit pair issues; at exactly 160 the whole scope issues.
#[tokio::test]
async fn native_ticket_authority_workspace_scope_too_wide_is_refused_whole() -> Result {
    with_host(async |host| check_ticket_issuance_refuses_a_scope_wider_than_one_ticket(host).await)
        .await
}

/// Stage, grace, retirement and an emergency revocation reaching open native feeds.
#[tokio::test]
async fn native_ticket_authority_key_rotation_and_emergency_revocation() -> Result {
    with_host(async |host| {
        check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds(host).await
    })
    .await
}
