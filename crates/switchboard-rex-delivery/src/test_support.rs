//! Deterministic ports with typed screen outcomes only.
use crate::{
    domain::{
        ComposerState, Foreground, OpenChat, RexInstanceId, RexInteractiveHarness, RexKeys,
        RexNudgeKind, RexSessionId, RexUnavailableReason, SavedRexPane, VerifiedRexTarget,
    },
    ports::{
        AdmittedSessionLookupError, AdmittedSessionLookupPort, AncestorProcess, BoxFuture,
        OpenChatPort, ProcessAncestors, ProcessIncarnationPort, ProcessStart, RexBindingStoreError,
        RexBindingStorePort, RexDeliveryPort, RexResult, RexSessionClient, TerminalState,
    },
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use workspace_ids::SessionRef;

const BOUND_PID: i32 = 40;
pub struct Surface {
    pub input_delay: Option<(Arc<dyn router_clock::RuntimeClock>, std::time::Duration)>,
    pub admitted: bool,
    /// While set, no other chat is admitted.
    pub admitted_only: Option<SessionRef>,
    /// Runs once, right after a line was typed without its Enter.
    pub after_line: Option<Box<dyn FnOnce() + Send>>,
    pub descendant: bool,
    /// When set, returned verbatim by `with_ancestors` instead of `[caller, pid]`.
    pub ancestors: Option<Vec<i32>>,
    /// When set, returned by `ProcessIncarnationPort::router_pid`.
    pub router_pid: Option<i32>,
    pub pid: i32,
    pub started: Option<i64>,
    pub uid: u32,
    pub name: String,
    pub instance: uuid::Uuid,
    pub no_foreground: bool,
    pub closed: bool,
    pub focused: bool,
    pub client: Option<String>,
    pub lost: bool,
    /// What the program in the pane, process 40, says to Rex. Nothing when empty.
    pub status: String,
    /// The chat that each run says it has open.
    pub open_chat: OpenChat,
    pub composer: ComposerState,
    pub password: bool,
    pub cooked: bool,
    pub disabled: bool,
    pub failure: Option<&'static str>,
    pub inspection_unavailable: bool,
    pub calls: Vec<&'static str>,
    pub sent: Vec<(String, RexNudgeKind)>,
    /// What a Router restart keeps.
    pub saved: Vec<(SessionRef, SavedRexPane)>,
    /// What stood in the input line each time something was typed.
    pub typed_over: Vec<(RexKeys, ComposerState)>,
    /// Wakes waiters whenever a nudge is appended to `sent`.
    pub sent_notify: Arc<tokio::sync::Notify>,
}
impl Default for Surface {
    fn default() -> Self {
        Self {
            input_delay: None,
            admitted: true,
            admitted_only: None,
            after_line: None,
            descendant: true,
            ancestors: None,
            router_pid: None,
            pid: BOUND_PID,
            started: Some(1234),
            uid: 501,
            name: "codex".into(),
            instance: uuid::Uuid::from_u128(0x019f0000000070008000000000000001),
            no_foreground: false,
            closed: false,
            focused: true,
            client: Some("app".into()),
            lost: false,
            status: "idle".into(),
            open_chat: OpenChat::NeverTold,
            composer: ComposerState::Empty,
            password: false,
            cooked: false,
            disabled: false,
            failure: None,
            inspection_unavailable: false,
            calls: Vec::new(),
            sent: Vec::new(),
            saved: Vec::new(),
            typed_over: Vec::new(),
            sent_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }
}
#[derive(Default, Clone)]
pub struct FakeRex(pub Arc<Mutex<Surface>>);
impl FakeRex {
    pub fn state(&self) -> MutexGuard<'_, Surface> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn sent_notify(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.state().sent_notify)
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
        session: &'a SessionRef,
        _: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>> {
        let state = self.state();
        if state.failure == Some("admission") {
            return Box::pin(std::future::ready(Err(AdmittedSessionLookupError)));
        }
        let admitted = state.admitted && state.admitted_only.as_ref().is_none_or(|s| s == session);
        Box::pin(std::future::ready(Ok(admitted)))
    }
}
impl ProcessIncarnationPort for FakeRex {
    fn inspect_ancestors<'a>(
        &'a self,
        pids: &'a [i32],
    ) -> BoxFuture<'a, Option<Vec<AncestorProcess>>> {
        let state = self.state();
        let answer = if state.failure == Some("ps") || state.inspection_unavailable {
            None
        } else if pids.contains(&state.pid)
            && let Some(started_at_ms) = state.started
        {
            Some(vec![AncestorProcess {
                program: Foreground {
                    pid: state.pid,
                    user_id: state.uid,
                    name: state.name.clone(),
                    path: None,
                    script: None,
                },
                started_at_ms,
            }])
        } else {
            Some(Vec::new())
        };
        Box::pin(std::future::ready(answer))
    }
    fn owner_uid(&self) -> u32 {
        501
    }
    fn router_pid(&self) -> Option<i32> {
        self.state().router_pid
    }
    fn started_at(&self, _: i32) -> BoxFuture<'_, ProcessStart> {
        let mut state = self.state();
        state.calls.push("ps");
        Box::pin(std::future::ready(if state.failure == Some("ps") {
            ProcessStart::NoAnswer
        } else {
            state.started.map_or(ProcessStart::Gone, ProcessStart::AtMs)
        }))
    }
    fn with_ancestors(&self, caller: i32) -> BoxFuture<'_, ProcessAncestors> {
        let state = self.state();
        Box::pin(std::future::ready(if state.failure == Some("ancestry") {
            ProcessAncestors::NoAnswer
        } else if let Some(chain) = &state.ancestors {
            ProcessAncestors::Known(chain.clone())
        } else if state.descendant {
            ProcessAncestors::Known(vec![caller, state.pid])
        } else {
            ProcessAncestors::Known(vec![caller])
        }))
    }
}
impl OpenChatPort for FakeRex {
    fn open_chat(&self, _: RexInteractiveHarness, _: i32, _: i64) -> BoxFuture<'_, OpenChat> {
        Box::pin(std::future::ready(self.state().open_chat.clone()))
    }
}
impl RexBindingStorePort for FakeRex {
    fn load(&self) -> BoxFuture<'_, Result<crate::ports::LoadedRexPanes, RexBindingStoreError>> {
        let state = self.state();
        Box::pin(std::future::ready(if state.failure == Some("load") {
            Err(RexBindingStoreError("saved panes unavailable".into()))
        } else {
            Ok(crate::ports::LoadedRexPanes {
                panes: state.saved.clone(),
                unreadable: 0,
            })
        }))
    }
    fn save<'a>(
        &'a self,
        session: &'a SessionRef,
        pane: SavedRexPane,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>> {
        let mut state = self.state();
        state.saved.retain(|(saved, earlier)| {
            saved != session && (&earlier.server, &earlier.block) != (&pane.server, &pane.block)
        });
        state.saved.push((session.clone(), pane));
        Box::pin(std::future::ready(Ok(())))
    }
    fn is_saved(&self, binding: uuid::Uuid) -> BoxFuture<'_, Result<bool, RexBindingStoreError>> {
        let state = self.state();
        let saved = state
            .saved
            .iter()
            .any(|(_, pane)| pane.binding_id == binding);
        Box::pin(std::future::ready(Ok(saved)))
    }
    fn remove<'a>(
        &'a self,
        _: &'a SessionRef,
        binding: uuid::Uuid,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>> {
        self.state()
            .saved
            .retain(|(_, pane)| pane.binding_id != binding);
        Box::pin(std::future::ready(Ok(())))
    }
}
impl RexDeliveryPort for FakeRex {
    fn server_status<'a>(
        &'a self,
        _: &'a VerifiedRexTarget,
    ) -> RexResult<'a, (RexInstanceId, u32)> {
        let failure = match self.state().failure {
            Some("unreachable") => Some(RexUnavailableReason::ServerUnreachable),
            Some("reply") => Some(RexUnavailableReason::ProtocolError("reply")),
            Some("api") => Some(RexUnavailableReason::RexTooOld),
            Some("permissions") => Some(RexUnavailableReason::InvalidSocketPermissions),
            Some("binary") => Some(RexUnavailableReason::RexBinaryMissing),
            _ => None,
        };
        if let Some(reason) = failure {
            return Box::pin(std::future::ready(Err(reason)));
        }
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
            statuses: (!s.status.is_empty())
                .then(|| (Some(BOUND_PID), s.status.clone()))
                .into_iter()
                .collect(),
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
            if s.no_foreground {
                return None;
            }
            Some(Foreground {
                pid: s.pid,
                user_id: s.uid,
                name: s.name.clone(),
                path: None,
                script: None,
            })
        })
    }
    fn type_keys<'a>(&'a self, t: &'a VerifiedRexTarget, keys: RexKeys) -> RexResult<'a, ()> {
        Box::pin(async move {
            let delay = self.state().input_delay.clone();
            if let Some((clock, duration)) = delay {
                clock.sleep_for(duration).await;
            }
            let mut surface = self.state();
            surface.calls.push("input");
            let found = surface.composer;
            surface.typed_over.push((keys, found));
            let submitted = match (keys, found) {
                (RexKeys::LineAndEnter(kind), _) => Some(kind),
                (RexKeys::Line(kind), ComposerState::Empty) => {
                    surface.composer = ComposerState::HoldsOurLine(kind);
                    None
                }
                (RexKeys::Enter, ComposerState::HoldsOurLine(kind)) => Some(kind),
                (RexKeys::Line(_) | RexKeys::Enter, _) => None,
            };
            let sent_notify = if let Some(kind) = submitted {
                surface.sent.push((t.block().as_str().into(), kind));
                surface.composer = ComposerState::Empty;
                Some(Arc::clone(&surface.sent_notify))
            } else {
                None
            };
            let after_line = matches!(keys, RexKeys::Line(_)).then(|| surface.after_line.take());
            drop(surface);
            if let Some(notify) = sent_notify {
                notify.notify_waiters();
            }
            if let Some(change) = after_line.flatten() {
                change();
            }
            Ok(())
        })
    }
}
