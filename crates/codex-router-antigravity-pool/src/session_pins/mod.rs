//! Derived session routing pins for the managed profile doors.
use super::{AntigravityAccountPool, PoolError, Uuid, lock};

impl AntigravityAccountPool {
    /// Read the same family and freshness evidence used when reserving this profile.
    pub fn session_quota(
        &self,
        session: &str,
        id: Uuid,
    ) -> Option<switchboard_session_payloads::session_account::SessionAccountQuotaSummary> {
        use codex_router_selection::antigravity_account_selection::{
            Capacity, FamilyQuotaReading, ModelFamily, family_capacity,
        };
        use switchboard_session_payloads::session_account::{
            AccountModelFamily, SessionAccountQuotaSummary,
        };
        let state = lock(&self.state);
        let profile = state.profiles.get(&id)?;
        let family = state
            .family
            .get(session)
            .copied()
            .unwrap_or(ModelFamily::Gemini);
        let snapshot = profile.snapshot.as_ref();
        let mark = profile.marks.get(&family).copied();
        let now = self.clock.utc_now();
        let capacity = family_capacity(snapshot, mark, family, now);
        let bucket = snapshot.and_then(|s| {
            match match family {
                ModelFamily::Gemini => &s.gemini,
                ModelFamily::ThirdParty => &s.third_party,
            } {
                FamilyQuotaReading::Known(rows) => rows
                    .iter()
                    .filter(|row| !row.disabled)
                    .min_by(|a, b| a.remaining_fraction.total_cmp(&b.remaining_fraction)),
                FamilyQuotaReading::Unknown => None,
            }
        });
        let (remaining_basis_points, reset_at_ms) = match capacity {
            Capacity::Exhausted(reset) => (Some(0), reset.map(|t| t.timestamp_millis())),
            Capacity::Known(fraction) => (
                format!("{:.0}", fraction * 10000.0)
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n <= 10000),
                bucket
                    .and_then(|row| row.reset_at)
                    .map(|t| t.timestamp_millis()),
            ),
            Capacity::Unknown => (None, None),
        };
        Some(SessionAccountQuotaSummary {
            remaining_basis_points,
            reset_at_ms,
            floor_basis_points: None,
            window_label: bucket.and_then(|row| match row.window.as_str() {
                "5h" | "weekly" => Some(row.window.clone()),
                _ => None,
            }),
            observed_at_ms: snapshot
                .map(|s| s.read_at.timestamp_millis())
                .into_iter()
                .chain(mark.map(|m| m.observed_at.timestamp_millis()))
                .max(),
            stale: capacity == Capacity::Unknown,
            model_family: Some(match family {
                ModelFamily::Gemini => AccountModelFamily::Gemini,
                ModelFamily::ThirdParty => AccountModelFamily::ThirdParty,
            }),
        })
    }

    pub fn record_front(
        &self,
        id: Uuid,
        process: Option<(u32, std::path::PathBuf)>,
        retirement: tokio_util::sync::CancellationToken,
    ) {
        let mut state = lock(&self.state);
        state.fronts.remove(&id);
        if let Some((pid, executable)) = process {
            state.fronts.insert(id, (pid, executable, retirement));
        }
    }
    pub fn managed_front(
        &self,
        id: Uuid,
    ) -> Option<acp_provider_adapters::antigravity_chat_migration::holders::ManagedFront> {
        let state = lock(&self.state);
        let (pid, executable, retirement) = state.fronts.get(&id)?;
        if retirement.is_cancelled() {
            return None;
        }
        Some(
            acp_provider_adapters::antigravity_chat_migration::holders::ManagedFront {
                pid: *pid,
                executable: executable.clone(),
                retirement: retirement.clone(),
            },
        )
    }

    pub fn pin(&self, session: &str) -> Result<Uuid, PoolError> {
        lock(&self.state)
            .pins
            .get(session)
            .copied()
            .ok_or(PoolError::Unavailable)
    }
    pub fn record_pin(&self, session: String, id: Uuid) -> Result<(), PoolError> {
        self.account(id)?;
        if *lock(&self.state).pins.entry(session).or_insert(id) != id {
            return Err(PoolError::Unavailable);
        }
        Ok(())
    }
    /// Reflect a committed store rebind, including replay after a restart.
    pub fn rebind_pin(&self, session: &str, from: Uuid, to: Uuid) -> Result<(), PoolError> {
        self.account(to)?;
        let mut state = lock(&self.state);
        let current = state.pins.entry(session.to_owned()).or_insert(from);
        if *current != from && *current != to {
            return Err(PoolError::Unavailable);
        }
        *current = to;
        Ok(())
    }
}
