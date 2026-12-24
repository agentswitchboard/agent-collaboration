//! Deterministic ports with typed screen outcomes only.
use crate::{
    domain::{
        ComposerState, RexInstanceId, RexInteractiveHarness, RexNudgeKind, RexSessionId,
        RexUnavailableReason, VerifiedRexTarget,
    },
    ports::{
        AdmittedSessionLookupError, AdmittedSessionLookupPort, BoxFuture, Foreground,
        ProcessIncarnationPort, RexDeliveryPort, RexResult, RexSessionClient, TerminalState,
    },
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use workspace_ids::SessionRef;

pub struct Surface {
    pub input_delay: Option<(Arc<dyn router_clock::RuntimeClock>, std::time::Duration)>,
    pub admitted: bool,
    pub descendant: bool,
    pub pid: i32,
    pub started: Option<i64>,
    pub uid: u32,
    pub name: String,
    pub instance: uuid::Uuid,
    pub closed: bool,
    pub focused: bool,
    pub client: Option<String>,
    pub lost: bool,
    pub status: String,
    pub composer: ComposerState,
    pub password: bool,
    pub cooked: bool,
    pub disabled: bool,
    pub failure: Option<&'static str>,
    pub calls: Vec<&'static str>,
    pub sent: Vec<(String, RexNudgeKind)>,
}
impl Default for Surface {
    fn default() -> Self {
        Self {
            input_delay: None,
            admitted: true,
            descendant: true,
            pid: 40,
            started: Some(1234),
            uid: 501,
            name: "codex".into(),
            instance: uuid::Uuid::from_u128(0x019f0000000070008000000000000001),
            closed: false,
            focused: true,
            client: Some("app".into()),
            lost: false,
            status: "working".into(),
            composer: ComposerState::Empty,
            password: false,
            cooked: false,
            disabled: false,
            failure: None,
            calls: Vec::new(),
            sent: Vec::new(),
        }
    }
}
#[derive(Default, Clone)]
pub struct FakeRex(pub Arc<Mutex<Surface>>);
impl FakeRex {
    pub fn state(&self) -> MutexGuard<'_, Surface> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn read<T: Send + 'static>(
        &self,
        name: &'static str,
        read: impl FnOnce(&Surface) -> T,
    ) -> RexResult<'_, T> {
        let mut state = self.state();
        state.calls.push(name);
        Box::pin(std::future::ready(if state.failure == Some(name) {
            Err(RexUnavailableReason::Timeout)
        } else {
            Ok(read(&state))
        }))
    }
}
impl AdmittedSessionLookupPort for FakeRex {
    fn is_admitted_interactive_session<'a>(
        &'a self,
        _: &'a SessionRef,
        _: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>> {
        Box::pin(std::future::ready(Ok(self.state().admitted)))
    }
}
impl ProcessIncarnationPort for FakeRex {
    fn owner_uid(&self) -> u32 {
        501
    }
    fn started_at_ms(&self, _: i32) -> BoxFuture<'_, Option<i64>> {
        let mut state = self.state();
        state.calls.push("ps");
        Box::pin(std::future::ready(state.started))
    }
    fn is_same_or_descendant(&self, _: i32, _: i32) -> BoxFuture<'_, bool> {
        Box::pin(std::future::ready(self.state().descendant))
    }
}
impl RexDeliveryPort for FakeRex {
    fn server_status<'a>(
        &'a self,
        _: &'a VerifiedRexTarget,
    ) -> RexResult<'a, (RexInstanceId, u32)> {
        self.read("status", |s| (RexInstanceId(s.instance), 501))
    }
    fn inspect<'a>(&'a self, _: &'a VerifiedRexTarget) -> RexResult<'a, RexSessionId> {
        if self.state().closed {
            return Box::pin(std::future::ready(Err(RexUnavailableReason::BlockClosed)));
        }
        self.read("inspect", |_| RexSessionId("session:test".into()))
    }
    fn terminal_state<'a>(&'a self, _: &'a VerifiedRexTarget) -> RexResult<'a, TerminalState> {
        self.read("terminal", |s| TerminalState {
            canonical: s.password || s.cooked,
            echo: s.cooked,
            signals: s.cooked,
            keyboard_disabled: s.disabled,
            statuses: vec![(None, s.status.clone())],
        })
    }
    fn focused<'a>(&'a self, t: &'a VerifiedRexTarget, _: &'a RexSessionId) -> RexResult<'a, bool> {
        self.read("view", |s| s.focused && t.block().as_str().ends_with('1'))
    }
    fn clients<'a>(
        &'a self,
        _: &'a VerifiedRexTarget,
        _: &'a RexSessionId,
    ) -> RexResult<'a, Vec<RexSessionClient>> {
        self.read("clients", |s| {
            vec![RexSessionClient {
                kind: s.client.clone(),
                connection_state: s.lost.then(|| "lost".into()),
            }]
        })
    }
    fn probe_composer<'a>(
        &'a self,
        _: &'a VerifiedRexTarget,
        _: RexInteractiveHarness,
    ) -> RexResult<'a, ComposerState> {
        self.read("format", |s| s.composer)
    }
    fn process<'a>(&'a self, _: &'a VerifiedRexTarget) -> RexResult<'a, Option<Foreground>> {
        self.read("process", |s| {
            Some(Foreground {
                pid: s.pid,
                user_id: s.uid,
                name: s.name.clone(),
                script: None,
            })
        })
    }
    fn send_atomic_nudge<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        kind: RexNudgeKind,
    ) -> RexResult<'a, ()> {
        Box::pin(async move {
            let delay = self.state().input_delay.clone();
            if let Some((clock, duration)) = delay {
                clock.sleep_for(duration).await;
            }
            let mut surface = self.state();
            surface.calls.push("input");
            surface.sent.push((t.block().as_str().into(), kind));
            Ok(())
        })
    }
}
