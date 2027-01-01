//! Expected provider effects, derived solely from the operations in the history.
use super::{GEMINI, OPUS, sid};
use central_engine_test_support::reach::ReachTracker;
use collaboration_protocol::SessionRef;
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

const CADENCE_MINUTES: u64 = 25;
const MISSED_FIRE_GRACE_MINUTES: u64 = 2;
const WINDOW_MINUTES: u64 = 4 * 60;

struct Session {
    account: Uuid,
    live: bool,
    busy: bool,
    disabled: bool,
    confirmed_model: Option<&'static str>,
    last_real_end: Option<u64>,
    last_activity_at: Option<u64>,
    armed_deadline: Option<u64>,
}

#[derive(Default)]
pub(super) struct WarmOracle {
    minutes: u64,
    sessions: HashMap<String, Session>,
}

impl WarmOracle {
    /// Recomputes `armed_deadline` for a session at `now`. Returns `true` when an
    /// otherwise-eligible session inside its keep-warm window dropped a missed ping.
    fn reschedule(session: &mut Session, now: u64) -> bool {
        let eligible = session.live
            && !session.busy
            && !session.disabled
            && session.confirmed_model != Some(OPUS)
            && session
                .last_real_end
                .is_some_and(|end| now - end < WINDOW_MINUTES);
        if eligible && let Some(ended_at) = session.last_activity_at {
            // Whole-minute advances mean within SCHEDULE_MISSED_WARM_GRACE (30s) is <= 0m late.
            if now <= ended_at + CADENCE_MINUTES {
                session.armed_deadline = Some(ended_at + CADENCE_MINUTES);
                return false;
            }
            session.armed_deadline = None;
            return true;
        }
        session.armed_deadline = None;
        false
    }

    pub(super) fn load(&mut self, target: &SessionRef, account: Uuid) {
        // The peer remembers a session's model on reload. A new owner starts cold.
        let session = self.sessions.entry(sid(target)).or_insert(Session {
            account,
            live: false,
            busy: false,
            disabled: false,
            confirmed_model: Some(GEMINI),
            last_real_end: None,
            last_activity_at: None,
            armed_deadline: None,
        });
        assert_eq!(session.account, account);
        session.live = true;
    }

    pub(super) fn unload_account(&mut self, account: Uuid) {
        for session in self.sessions.values_mut().filter(|s| s.account == account) {
            session.live = false;
            session.busy = false;
            session.last_real_end = None;
            session.last_activity_at = None;
            session.armed_deadline = None;
        }
    }

    pub(super) fn close(&mut self, target: &SessionRef) {
        assert!(self.sessions.remove(&sid(target)).is_some_and(|s| s.live));
    }

    fn session(&mut self, target: &SessionRef) -> &mut Session {
        self.sessions.get_mut(&sid(target)).expect("known session")
    }

    pub(super) fn live(&mut self, target: &SessionRef) -> bool {
        self.session(target).live
    }

    pub(super) fn set_disabled(
        &mut self,
        target: &SessionRef,
        disabled: bool,
        reach: &mut ReachTracker,
    ) {
        let now = self.minutes;
        self.session(target).disabled = disabled;
        // `disable_session` sends a machine-scoped policy notice affecting every live idle session.
        for session in self.sessions.values_mut() {
            if Self::reschedule(session, now) {
                reach.mark("missed_ping_dropped");
            }
        }
    }

    pub(super) fn set_model(
        &mut self,
        target: &SessionRef,
        model: &'static str,
        reach: &mut ReachTracker,
    ) {
        let now = self.minutes;
        let session = self.session(target);
        session.confirmed_model = Some(model);
        if Self::reschedule(session, now) {
            reach.mark("missed_ping_dropped");
        }
    }

    pub(super) fn start_busy(&mut self, target: &SessionRef) {
        let session = self.session(target);
        assert!(session.live);
        session.busy = true;
        session.armed_deadline = None;
    }

    pub(super) fn finish_turn(&mut self, target: &SessionRef) {
        let now = self.minutes;
        let session = self.session(target);
        assert!(session.live);
        session.busy = false;
        session.last_activity_at = Some(now);
        session.last_real_end = Some(now);
        Self::reschedule(session, now);
    }

    pub(super) fn advance(&mut self, minutes: u8) {
        self.minutes += u64::from(minutes);
    }

    // A warm reply restarts the cadence, but only a real turn extends the window.
    // An armed timer that wakes past `missed_fire_grace` (2m) drops to cold instead of firing.
    pub(super) fn due(&self, busy: Option<&SessionRef>) -> BTreeSet<String> {
        let busy = busy.map(sid);
        self.sessions
            .iter()
            .filter(|(id, session)| {
                session.live
                    && !session.busy
                    && !session.disabled
                    && session.confirmed_model != Some(OPUS)
                    && busy.as_ref() != Some(*id)
                    && session
                        .last_real_end
                        .is_some_and(|end| self.minutes - end < WINDOW_MINUTES)
                    && session.armed_deadline.is_some_and(|deadline| {
                        self.minutes >= deadline
                            && self.minutes - deadline <= MISSED_FIRE_GRACE_MINUTES
                    })
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn verify(
        &mut self,
        expected: &BTreeSet<String>,
        mut frames: Vec<String>,
        advanced: bool,
        reach: &mut ReachTracker,
    ) {
        frames.sort();
        assert_eq!(
            frames,
            expected.iter().cloned().collect::<Vec<_>>(),
            "I7: exact warm prompt recipients at minute {}",
            self.minutes
        );
        // Any armed timer whose deadline was reached without firing was suppressed to Cold.
        for (id, session) in &mut self.sessions {
            if !expected.contains(id)
                && session
                    .armed_deadline
                    .is_some_and(|deadline| self.minutes >= deadline)
            {
                if session
                    .last_real_end
                    .is_some_and(|end| self.minutes - end < WINDOW_MINUTES)
                {
                    reach.mark("missed_ping_dropped");
                }
                session.armed_deadline = None;
            }
        }
        for id in frames {
            let session = self.sessions.get_mut(&id).expect("warm recipient");
            assert!(session.live && !session.disabled && session.confirmed_model != Some(OPUS));
            session.last_activity_at = Some(self.minutes);
            Self::reschedule(session, self.minutes);
            if advanced {
                reach.mark("due_session_warmed");
            }
        }
        if advanced {
            for session in self.sessions.values().filter(|session| {
                session.live
                    && session
                        .last_activity_at
                        .is_some_and(|last| self.minutes - last >= CADENCE_MINUTES)
            }) {
                if session.disabled {
                    reach.mark("disabled_silent");
                }
                if session.confirmed_model == Some(OPUS) {
                    reach.mark("opus_silent");
                }
            }
        }
    }
}

// A clock advance wakes timers but does not run them. The current-thread
// executor parks only after all runnable work (including policy polls that
// schedule an immediately due fire) has run. I/O still needs its own receipts.
#[derive(Clone, Default)]
pub(super) struct SchedulerIdle(
    std::sync::Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
);

impl SchedulerIdle {
    pub(super) fn parked(&self) {
        if let Some(sender) = self.0.lock().expect("idle signal").take() {
            let _closed = sender.send(());
        }
    }

    pub(super) async fn wait(&self) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        *self.0.lock().expect("idle signal") = Some(sender);
        receiver.await.expect("scheduler reached idle");
    }
}

use hegel::generators as gs;
#[derive(Debug)]
pub(super) enum Action {
    Create,
    RealPrompt { hold: bool },
    Release,
    Advance(u8),
    Reauth { fail: bool },
    Exit,
    Wake,
    Policy { disabled: bool },
    Model { opus: bool },
    LateRoots,
    LateObserver,
    ReloadOrClose { close: bool },
    Schedule,
}

fn draw(case: &hegel::TestCase) -> Action {
    let flag = || case.draw(gs::booleans());
    match case.draw(gs::integers::<u8>().max_value(12)) {
        0 => Action::Create,
        1 => Action::RealPrompt { hold: flag() },
        2 => Action::Release,
        3 => Action::Advance(case.draw(gs::integers::<u8>().min_value(1).max_value(26))),
        4 => Action::Reauth { fail: flag() },
        5 => Action::Exit,
        6 => Action::Wake,
        7 => Action::Policy { disabled: flag() },
        8 => Action::Model { opus: flag() },
        9 => Action::LateRoots,
        10 => Action::LateObserver,
        11 => Action::ReloadOrClose { close: flag() },
        _ => Action::Schedule,
    }
}

pub(super) fn draw_history(case: &hegel::TestCase) -> (usize, Vec<(usize, Action)>) {
    let accounts = case.draw(gs::integers::<usize>().min_value(3).max_value(4));
    let steps = case.draw(gs::integers::<usize>().min_value(25).max_value(45));
    let mut actions = Vec::with_capacity(steps);
    while actions.len() < steps {
        let index = case.draw(gs::integers::<usize>().max_value(accounts - 1));
        let action = draw(case);
        let pair_reload =
            matches!(action, Action::Reauth { fail: false }) && case.draw(gs::booleans());
        actions.push((index, action));
        if pair_reload && actions.len() < steps {
            actions.push((index, Action::ReloadOrClose { close: false }));
        }
    }
    (accounts, actions)
}
