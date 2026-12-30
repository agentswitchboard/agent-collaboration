use crate::{
    AccountHarnessKind, AccountProfileId, AccountRouterHookEventId, AdapterPortError,
    ExhaustionEpisodeId, ExhaustionScope, ProfileExhaustionBreakdown, ProfileIneligibilityReason,
    ProfileLoadSnapshot,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountRouterHookEvent {
    AccountNeedsSignIn {
        harness: AccountHarnessKind,
        profile_id: AccountProfileId,
        label: crate::ProfileLabel,
        reason: ProfileIneligibilityReason,
    },
    AccountSignedIn {
        harness: AccountHarnessKind,
        profile_id: AccountProfileId,
    },
    AccountFailoverTriggered {
        event_id: AccountRouterHookEventId,
        harness: AccountHarnessKind,
        from_profile_id: AccountProfileId,
        to_profile_id: AccountProfileId,
        reason: ProfileIneligibilityReason,
        load_snapshot: Vec<(AccountProfileId, ProfileLoadSnapshot)>,
        observed_at_ms: i64,
    },
    SessionPinnedAccountExhausted {
        event_id: AccountRouterHookEventId,
        harness: AccountHarnessKind,
        session: workspace_ids::SessionRef,
        owner_person_id: crate::PersonId,
        label: crate::ProfileLabel,
        available_siblings: usize,
        profile_id: AccountProfileId,
        reason: ProfileIneligibilityReason,
        load_snapshot: ProfileLoadSnapshot,
        reset_at_ms: Option<i64>,
        time_until_reset_ms: Option<i64>,
        failover_headroom_available: bool,
        observed_at_ms: i64,
    },
    AllAccountsExhausted {
        event_id: AccountRouterHookEventId,
        episode_id: ExhaustionEpisodeId,
        scope: ExhaustionScope,
        per_profile_breakdowns: Vec<ProfileExhaustionBreakdown>,
        load_snapshot: Vec<(AccountProfileId, ProfileLoadSnapshot)>,
        earliest_reset_at_ms: Option<i64>,
        time_until_earliest_reset_ms: Option<i64>,
        affected_sessions: Vec<workspace_ids::SessionRef>,
        observed_at_ms: i64,
    },
    PoolRecovered {
        event_id: AccountRouterHookEventId,
        episode_id: ExhaustionEpisodeId,
        scope: ExhaustionScope,
        healthy_count: u32,
        observed_at_ms: i64,
    },
}
pub trait AccountRouterHookPort: Send + Sync {
    fn emit(
        &self,
        event: AccountRouterHookEvent,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
}

impl<T: AccountRouterHookPort> AccountRouterHookPort for std::sync::Arc<T> {
    async fn emit(&self, event: AccountRouterHookEvent) -> Result<(), AdapterPortError> {
        self.as_ref().emit(event).await
    }
}
