//! Only the adapter can see terminal text or construct an input operation.
use crate::domain::{
    ComposerState, Foreground, OpenChat, RexInstanceId, RexInteractiveHarness, RexKeys,
    RexSessionId, RexUnavailableReason, SavedRexPane, VerifiedRexTarget,
};
use std::{future::Future, pin::Pin};
use workspace_ids::SessionRef;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type RexResult<'a, T> = BoxFuture<'a, Result<T, RexUnavailableReason>>;

pub struct TerminalState {
    pub canonical: bool,
    pub echo: bool,
    pub signals: bool,
    pub keyboard_disabled: bool,
    pub statuses: Vec<(Option<i32>, String)>,
}
pub struct RexSessionClient {
    pub connection_state: Option<String>,
    pub kind: Option<String>,
}

pub trait RexDeliveryPort: Send + Sync {
    fn server_status<'a>(
        &'a self,
        target: &'a VerifiedRexTarget,
    ) -> RexResult<'a, (RexInstanceId, u32)>;
    fn inspect<'a>(&'a self, target: &'a VerifiedRexTarget) -> RexResult<'a, RexSessionId>;
    fn terminal_state<'a>(&'a self, target: &'a VerifiedRexTarget) -> RexResult<'a, TerminalState>;
    fn focused<'a>(
        &'a self,
        target: &'a VerifiedRexTarget,
        session: &'a RexSessionId,
    ) -> RexResult<'a, bool>;
    fn clients<'a>(
        &'a self,
        target: &'a VerifiedRexTarget,
        session: &'a RexSessionId,
    ) -> RexResult<'a, Vec<RexSessionClient>>;
    fn probe_composer<'a>(
        &'a self,
        target: &'a VerifiedRexTarget,
        harness: RexInteractiveHarness,
    ) -> RexResult<'a, ComposerState>;
    fn process<'a>(&'a self, target: &'a VerifiedRexTarget) -> RexResult<'a, Option<Foreground>>;
    fn type_keys<'a>(&'a self, target: &'a VerifiedRexTarget, keys: RexKeys) -> RexResult<'a, ()>;
}
/// What a program itself says about one of its runs.
pub trait OpenChatPort: Send + Sync {
    fn open_chat(
        &self,
        harness: RexInteractiveHarness,
        pid: i32,
        started_at_ms: i64,
    ) -> BoxFuture<'_, OpenChat>;
}
/// What the operating system says about a process number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessStart {
    AtMs(i64),
    /// No such process of ours.
    Gone,
    /// The system gave no answer in time, which says nothing about the process.
    NoAnswer,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessAncestors {
    Known(Vec<i32>),
    NoAnswer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AncestorProcess {
    pub program: Foreground,
    pub started_at_ms: i64,
}

pub trait ProcessIncarnationPort: Send + Sync {
    /// Inspect callers without Rex. Omit exited PIDs and return None on inspection failure.
    fn inspect_ancestors<'a>(
        &'a self,
        pids: &'a [i32],
    ) -> BoxFuture<'a, Option<Vec<AncestorProcess>>>;
    fn owner_uid(&self) -> u32;
    fn router_pid(&self) -> Option<i32>;
    fn started_at(&self, pid: i32) -> BoxFuture<'_, ProcessStart>;
    /// The caller itself, its parent and so on, from one look at all processes.
    fn with_ancestors(&self, caller: i32) -> BoxFuture<'_, ProcessAncestors>;
}
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RexBindingStoreError(pub String);
#[derive(Debug, Default)]
pub struct LoadedRexPanes {
    pub panes: Vec<(SessionRef, SavedRexPane)>,
    pub unreadable: usize,
}
/// Where bindings outlive the Router: one pane for each chat, and one chat for each pane. A saved
/// chat takes the place of the earlier one in its pane.
pub trait RexBindingStorePort: Send + Sync {
    fn load(&self) -> BoxFuture<'_, Result<LoadedRexPanes, RexBindingStoreError>>;
    fn save<'a>(
        &'a self,
        session: &'a SessionRef,
        pane: SavedRexPane,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>>;
    /// Whether this binding still has its row: a full store lets old ones go, and a closed chat
    /// loses its own.
    fn is_saved(&self, binding: uuid::Uuid) -> BoxFuture<'_, Result<bool, RexBindingStoreError>>;
    fn remove<'a>(
        &'a self,
        session: &'a SessionRef,
        binding: uuid::Uuid,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>>;
}
#[derive(Debug)]
pub struct AdmittedSessionLookupError;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RexSessionKind {
    InteractiveAdmitted,
    Managed,
    NotKnown,
}

impl RexSessionKind {
    pub(crate) fn nudge_refusal(self, enabled: bool) -> Option<RexUnavailableReason> {
        match self {
            Self::InteractiveAdmitted => {
                (!enabled).then_some(RexUnavailableReason::FeatureDisabled)
            }
            Self::Managed | Self::NotKnown => Some(RexUnavailableReason::NotAdmitted),
        }
    }
}

pub trait AdmittedSessionLookupPort: Send + Sync {
    fn session_kind<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<RexSessionKind, AdmittedSessionLookupError>> {
        Box::pin(async move {
            Ok(
                if self
                    .is_admitted_interactive_session(session, harness)
                    .await?
                {
                    RexSessionKind::InteractiveAdmitted
                } else {
                    RexSessionKind::NotKnown
                },
            )
        })
    }

    fn is_admitted_interactive_session<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>>;
}
