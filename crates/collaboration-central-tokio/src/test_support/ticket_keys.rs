//! Central's ticket signing key for a fixture organization (`sessions/DEL-23`): the operator's
//! KEK document is installed and one key is staged one stage interval early, then activated at
//! the fixture clock's now, through the host's own custody. A Router linked afterwards gets a
//! ready ticket authority feed, and a person may ask for a workspace capability ticket.
use super::MachineLinkFixture;
use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_core::ticket_key_custody::{
    STAGE_INTERVAL_MS, activate_ticket_signing_key, stage_ticket_signing_key,
};
use collaboration_central_core::ticket_key_envelope::KekDocument;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, SyncTime};
use router_clock::RuntimeClock;

use crate::{NativeMlDsa65, NativeSeedKeyWrap};

/// A clock pinned at one instant, for one custody step.
#[derive(Clone, Copy)]
struct PinnedClock(i64);

impl Clock for PinnedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0)
    }
}

/// The fixture operator's one write KEK.
fn fixture_kek_document() -> Result<KekDocument> {
    use base64::Engine as _;
    let raw = format!(
        r#"[{{"kek_id":"0195c1e0-0000-7000-8000-000000000001","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    );
    Ok(KekDocument::parse_json(&raw)?)
}

impl MachineLinkFixture {
    /// Installs the KEK document and makes one ticket signing key active at the fixture clock's
    /// now; answers its kid.
    ///
    /// # Errors
    ///
    /// Central's custody refuses a step.
    pub async fn activate_ticket_signing_key(&self) -> Result<String> {
        let now_ms = self.clock.utc_now().timestamp_millis();
        let keys = fixture_kek_document()?;
        self.host
            .install_ticket_key_document(fixture_kek_document()?);
        let runtime = self.host.central(&self.organization_id).await?;
        let staged_at = PinnedClock(now_ms - STAGE_INTERVAL_MS);
        let staged = stage_ticket_signing_key(
            runtime.runtime().statement_host(),
            self.host.fixture_fleet_registry().as_ref(),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keys,
            &self.organization_id,
            &staged_at,
            &ClockIds::new(staged_at),
        )
        .await?;
        let activated_at = PinnedClock(now_ms);
        activate_ticket_signing_key(
            runtime.runtime().statement_host(),
            &self.organization_id,
            &staged.kid,
            &activated_at,
            &ClockIds::new(activated_at),
        )
        .await?;
        Ok(staged.kid)
    }
}
