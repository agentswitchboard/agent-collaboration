//! Only the adapter can see terminal text or construct an input operation.
use crate::domain::{
    ComposerState, RexInstanceId, RexInteractiveHarness, RexNudgeKind, RexSessionId,
    RexUnavailableReason, VerifiedRexTarget,
};
use std::{future::Future, pin::Pin};
use workspace_ids::SessionRef;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type RexResult<'a, T> = BoxFuture<'a, Result<T, RexUnavailableReason>>;

pub struct Foreground {
    pub pid: i32,
    pub user_id: u32,
    pub name: String,
    pub script: Option<String>,
}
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
    fn send_atomic_nudge<'a>(
        &'a self,
        target: &'a VerifiedRexTarget,
        kind: RexNudgeKind,
    ) -> RexResult<'a, ()>;
}
pub trait ProcessIncarnationPort: Send + Sync {
    fn owner_uid(&self) -> u32;
    fn started_at_ms(&self, pid: i32) -> BoxFuture<'_, Option<i64>>;
    fn is_same_or_descendant(&self, caller: i32, ancestor: i32) -> BoxFuture<'_, bool>;
}
#[derive(Debug)]
pub struct AdmittedSessionLookupError;
pub trait AdmittedSessionLookupPort: Send + Sync {
    fn is_admitted_interactive_session<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>>;
}
