#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The values the cache-warm runtime exchanges with its Host, and the two ports
//! the Host injects: the Central policy lookup and the warm prompt submitter.
use collaboration_protocol::SessionRef;
use provider_session_machines::{
    session_setting_machine::SettingValueId, session_warm_machine::WarmCadence as PolicyWarmCadence,
};
use session_event_model::InputId;
use std::{future::Future, pin::Pin};
use tokio_util::sync::CancellationToken;

pub use provider_session_machines::WarmRun;

/// Harness family matched by keep-warm policy overrides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmHarness {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

/// Scope of a committed (or reply-lost) local keep-warm override change.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum WarmChangeScope {
    Org(String),
    Workspace(String),
    Machine(String),
    Session(String),
}

/// Local mutation notice used to invalidate and refresh only matching sessions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WarmChangeNotice {
    pub scope: WarmChangeScope,
    pub harness: WarmHarness,
}

/// Authoritative Central scope identities observed for one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WarmSessionScope {
    pub organization_id: String,
    pub workspace_id: String,
    pub machine_id: String,
    pub central_session_id: String,
}

impl WarmSessionScope {
    #[must_use]
    pub fn matches_scope(&self, scope: &WarmChangeScope) -> bool {
        match scope {
            WarmChangeScope::Org(id) => self.organization_id == *id,
            WarmChangeScope::Workspace(id) => self.workspace_id == *id,
            WarmChangeScope::Machine(id) => self.machine_id == *id,
            WarmChangeScope::Session(id) => self.central_session_id == *id,
        }
    }
}

/// Authoritative policy resolved for one live session, plus its Central scope tuple.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedSessionWarmPolicy {
    /// `None` means explicitly disabled; `Some(cadence)` means enabled with `cadence`.
    pub cadence: Option<PolicyWarmCadence>,
    /// Central scope tuple used to filter subsequent local change notices.
    pub scope: Option<WarmSessionScope>,
}

/// Outcome of one Central policy lookup for a live session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarmPolicyLookup {
    /// Central answered with the authoritative policy and scope tuple.
    Resolved(ResolvedSessionWarmPolicy),
    /// Central could not be reached or did not confirm policy; carries the locally-registered
    /// scope when available so scope-filtered invalidation stays exact while offline.
    Unavailable { scope: Option<WarmSessionScope> },
}

pub type WarmPolicyResolveFuture<'a> = Pin<Box<dyn Future<Output = WarmPolicyLookup> + Send + 'a>>;

/// Resolves the authoritative Central keep-warm policy for one session on this Mac.
/// Returns `Unavailable` when Central is unavailable or the session has no active registration.
pub trait WarmPolicyResolver: Send + Sync + 'static {
    fn owed_retry_wake(&self) -> Option<futures_util::stream::BoxStream<'static, ()>> {
        None
    }

    fn changes(&self) -> Option<futures_util::stream::BoxStream<'static, Option<WarmChangeScope>>> {
        None
    }

    /// `confirmed_model` is the model the session's owner confirmed when the
    /// runtime asked; the answer must be for that model, so a model-specific
    /// override applies. `None` asks for the harness-wide policy.
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
        confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a>;
}

/// The model a warm prompt was authorized for. The session's owner admits the
/// prompt only while it still confirms that model, so a policy answered for the
/// previous model never warms the one the session runs now.
pub use provider_session_machines::session_owner::ModelAuthorization as WarmModelFence;

/// Why the submitter could not confirm a warm prompt start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmPromptRefusalReason {
    FenceCancelled,
    RecordMissing,
    SupervisorUnavailable,
    PinGateRefused,
    SessionBusy,
    OwnerRefused,
    Unknown,
}

pub type WarmPromptFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), WarmPromptRefusalReason>> + Send + 'a>>;

/// Sends the warm prompt to an idle session. Must refuse busy sessions, honour
/// `fence`, and refuse when the session's owner no longer confirms `model`'s model.
pub trait WarmPromptSubmitter: Send + Sync + 'static {
    fn history(&self) -> Option<&dyn WarmHistory> {
        None
    }
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        previous_pings: u32,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) -> WarmPromptFuture<'_>;
}

pub trait WarmHistory: Send + Sync {
    fn last_end<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> Pin<Box<dyn Future<Output = Option<switchboard_session_store::WarmProgress>> + Send + 'a>>;
    fn finish_ping<'a>(
        &'a self,
        target: &'a SessionRef,
        input: &'a InputId,
        progress: switchboard_session_store::WarmProgress,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
    fn record_end<'a>(
        &'a self,
        target: &'a SessionRef,
        ended_at_ms: i64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}
