use super::{CallHold, ready};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::Ordering};
use switchboard_session_command_service::{
    CentralRefused, CentralSessionCommandPort, ForkedChild, PortCall,
};
use switchboard_session_log::SessionLogKey;
use workspace_ids::CentralSessionId;

/// A stand-in for Central's list and registry: it can refuse a number of title publishes, and
/// it records every title it took and every fork it registered.
#[derive(Default)]
pub struct StandInCentral {
    pub agent: Mutex<std::sync::Weak<super::MadeUpAgent>>,
    pub lost_end: Mutex<Option<bool>>,
    pub ends: std::sync::atomic::AtomicUsize,
    pub fork_binding_hold: Mutex<Option<Arc<CallHold>>>,
    state: Mutex<CentralState>,
}

#[derive(Default)]
struct CentralState {
    refuse_publishes: u32,
    publish_attempts: u32,
    titles: Vec<(SessionLogKey, String)>,
    registrations: Vec<ForkedChild>,
    refuse_registrations: bool,
}

impl StandInCentral {
    fn state(&self) -> MutexGuard<'_, CentralState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next `count` publishes are refused.
    pub fn refuse_next_publishes(&self, count: u32) {
        self.state().refuse_publishes = count;
    }

    pub fn refuse_registrations(&self, refuse: bool) {
        self.state().refuse_registrations = refuse;
    }

    pub fn publish_attempts(&self) -> u32 {
        self.state().publish_attempts
    }

    /// The title Central's list holds for `session`, if any.
    pub fn title_of(&self, session: &SessionLogKey) -> Option<String> {
        self.state()
            .titles
            .iter()
            .rev()
            .find(|(key, _)| key == session)
            .map(|(_, title)| title.clone())
    }

    pub fn registrations(&self) -> Vec<ForkedChild> {
        self.state().registrations.clone()
    }
}

impl CentralSessionCommandPort for StandInCentral {
    fn end_session<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: workspace_ids::AttachmentGeneration,
    ) -> PortCall<'a, Result<switchboard_session_command_service::ArchiveOutcome, CentralRefused>>
    {
        self.ends.fetch_add(1, Ordering::SeqCst);
        let loss = self.lost_end.lock().expect("loss").take();
        ready(
            if loss == Some(false) || self.state().refuse_registrations {
                Err(CentralRefused("offline".into()))
            } else {
                if let Some(agent) = self.agent.lock().expect("agent").upgrade() {
                    agent.end_turn();
                    agent.set_loaded(false);
                    agent.refuse_new_work(
                        switchboard_session_payloads::CommandRefusalCode::SessionArchived,
                    );
                }
                if loss == Some(true) {
                    Err(CentralRefused("lost after settlement".into()))
                } else {
                    Ok(switchboard_session_command_service::ArchiveOutcome::Archived)
                }
            },
        )
    }
    fn publish_title<'call>(
        &'call self,
        session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        let mut state = self.state();
        state.publish_attempts += 1;
        let answer = if state.refuse_publishes > 0 {
            state.refuse_publishes -= 1;
            Err(CentralRefused("the list is unavailable".to_owned()))
        } else {
            state.titles.push((session.clone(), title.to_owned()));
            Ok(())
        };
        ready(answer)
    }

    fn fork_binding<'call>(
        &'call self,
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<Option<CentralSessionId>, CentralRefused>> {
        let mut state = self.state();
        let answer = if state.refuse_registrations {
            Ok(None)
        } else {
            let number =
                if let Some(index) = state.registrations.iter().position(|saved| saved == child) {
                    index + 1
                } else {
                    state.registrations.push(child.clone());
                    state.registrations.len()
                };
            format!("01a22cde-9655-7901-9dfd-3bd58f3b3{number:03x}")
                .parse()
                .map(Some)
                .map_err(|_| CentralRefused("no id".to_owned()))
        };
        let hold = self
            .fork_binding_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async move {
            if let Some(hold) = hold {
                hold.hold().await;
            }
            answer
        })
    }
}
