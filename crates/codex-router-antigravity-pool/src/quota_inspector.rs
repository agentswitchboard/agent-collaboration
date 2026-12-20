use super::{AntigravityAccountPool, ExhaustionMark, ModelFamily, PROBE_LIMIT, lock};
use acp_client_runtime::owner_wire::{QuotaFuture, TurnQuotaInspector};
use acp_provider_adapters::antigravity_steps::{
    QuotaRefusal, inspect_turn, quota_banner, turn_cursor,
};
use provider_session_machines::session_owner::{ProviderWireFailure, ProviderWireFailureKind};
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

struct ProfileInspector {
    pool: Arc<AntigravityAccountPool>,
    id: Uuid,
    label: String,
    home: PathBuf,
}
impl AntigravityAccountPool {
    pub fn inspector(
        self: &Arc<Self>,
        id: Uuid,
    ) -> Result<Arc<dyn TurnQuotaInspector>, super::PoolError> {
        Ok(Arc::new(self.profile_inspector(id)?))
    }

    fn profile_inspector(self: &Arc<Self>, id: Uuid) -> Result<ProfileInspector, super::PoolError> {
        let account = self.account(id)?;
        Ok(ProfileInspector {
            pool: self.clone(),
            id,
            label: account.label.as_str().into(),
            home: account.profile_home.path().to_owned(),
        })
    }

    #[cfg(feature = "test-support")]
    pub fn observe_fixture_refusal(
        self: &Arc<Self>,
        id: Uuid,
        session: &str,
        reset_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<ProviderWireFailure, super::PoolError> {
        Ok(self.profile_inspector(id)?.failure(
            session,
            Some(QuotaRefusal {
                model: None,
                reset_at: Some(reset_at),
            }),
        ))
    }
}
impl ProfileInspector {
    fn failure(&self, session: &str, refusal: Option<QuotaRefusal>) -> ProviderWireFailure {
        let now = self.pool.clock.utc_now();
        let correlation_id = Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            u64::try_from(now.timestamp()).unwrap_or_default(),
            now.timestamp_subsec_nanos(),
        ));
        let mut state = lock(&self.pool.state);
        let (kind, detail) = if let Some(refusal) = refusal {
            let family = refusal
                .model
                .as_deref()
                .map(|m| ModelFamily::for_model(Some(m)))
                .or_else(|| state.family.get(session).copied())
                .unwrap_or(ModelFamily::Gemini);
            if let Some(profile) = state.profiles.get_mut(&self.id) {
                profile.marks.insert(
                    family,
                    ExhaustionMark {
                        observed_at: now,
                        reset_at: refusal.reset_at,
                    },
                );
            }
            let reset = refusal
                .reset_at
                .map_or_else(String::new, |at| format!(", resets {}", at.to_rfc3339()));
            (
                ProviderWireFailureKind::QuotaExhausted,
                format!(
                    "Antigravity account '{}' is out of quota (RESOURCE_EXHAUSTED){reset}",
                    self.label
                ),
            )
        } else {
            (
                ProviderWireFailureKind::QuotaInspectionUnavailable,
                format!(
                    "Antigravity account '{}' emitted a quota banner and the turn could not be inspected",
                    self.label
                ),
            )
        };
        if state.details.len() >= 1024 {
            state.details.pop_first();
        }
        state.details.insert(correlation_id, detail);
        ProviderWireFailure {
            kind,
            code: 429,
            correlation_id,
        }
    }
}
impl TurnQuotaInspector for ProfileInspector {
    fn capture<'a>(&'a self, session: &'a str) -> QuotaFuture<'a, Option<i64>> {
        Box::pin(async move {
            router_clock::timeout(
                &*self.pool.clock,
                PROBE_LIMIT,
                turn_cursor(&self.home, session),
            )
            .await
            .ok()
            .and_then(Result::ok)
        })
    }
    fn coded_exhaustion(&self, session: &str) -> ProviderWireFailure {
        self.failure(
            session,
            Some(QuotaRefusal {
                model: None,
                reset_at: None,
            }),
        )
    }
    fn inspect<'a>(
        &'a self,
        session: &'a str,
        cursor: Option<i64>,
        response: &'a str,
    ) -> QuotaFuture<'a, Option<ProviderWireFailure>> {
        Box::pin(async move {
            let now = self.pool.clock.utc_now();
            match router_clock::timeout(
                &*self.pool.clock,
                PROBE_LIMIT,
                inspect_turn(&self.home, session, cursor, now),
            )
            .await
            {
                Ok(Ok(Some(quota))) => Some(self.failure(session, Some(quota))),
                Ok(Ok(None)) => {
                    let mut state = lock(&self.pool.state);
                    let family = state
                        .family
                        .get(session)
                        .copied()
                        .unwrap_or(ModelFamily::Gemini);
                    if let Some(profile) = state.profiles.get_mut(&self.id) {
                        profile.marks.remove(&family);
                    }
                    None
                }
                _ if quota_banner(response) => Some(self.failure(session, None)),
                _ => None,
            }
        })
    }
}
