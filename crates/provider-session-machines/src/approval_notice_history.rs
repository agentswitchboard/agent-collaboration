//! Per-run history of actual notice submissions. Central retains the unread request.
use std::{collections::BTreeMap, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeStart {
    First,
    Repeat,
    Join,
    AlreadyHandled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeResult {
    Taken,
    DefiniteFailure,
    Unclear,
}

impl From<crate::approval_notice_queue::DrainSettlement> for NoticeResult {
    fn from(result: crate::approval_notice_queue::DrainSettlement) -> Self {
        use crate::approval_notice_queue::DrainSettlement;
        match result {
            DrainSettlement::Accepted => Self::Taken,
            DrainSettlement::Uncertain => Self::Unclear,
            DrainSettlement::Definite | DrainSettlement::Terminal | DrainSettlement::BusyRace => {
                Self::DefiniteFailure
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum History {
    FirstPending,
    RepeatPending,
    UnclearOnce,
    Handled,
}

pub struct NoticeHistory<Key>(BTreeMap<Key, (History, Duration)>);

impl<Key> Default for NoticeHistory<Key> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<Key: Ord> NoticeHistory<Key> {
    /// Reserve the possible repeat before the caller can submit a second prompt.
    pub fn begin(&mut self, key: Key, now: Duration) -> NoticeStart {
        const RETENTION: Duration = Duration::from_secs(65 * 60);
        self.0.retain(|_, (state, since)| {
            matches!(state, History::FirstPending | History::RepeatPending)
                || now.saturating_sub(*since) <= RETENTION
        });
        match self.0.get_mut(&key) {
            Some((History::Handled, _)) => NoticeStart::AlreadyHandled,
            Some((History::FirstPending | History::RepeatPending, _)) => NoticeStart::Join,
            Some((phase @ History::UnclearOnce, _)) => {
                *phase = History::RepeatPending;
                NoticeStart::Repeat
            }
            None => {
                self.0.insert(key, (History::FirstPending, now));
                NoticeStart::First
            }
        }
    }

    /// Returns true only when the second submission also had an unknown result.
    pub fn settle(&mut self, key: &Key, result: NoticeResult) -> bool {
        let Some((phase, _)) = self.0.get_mut(key) else {
            return false;
        };
        let repeat = match phase {
            History::FirstPending => false,
            History::RepeatPending => true,
            History::Handled | History::UnclearOnce => return false,
        };
        match result {
            NoticeResult::Taken => *phase = History::Handled,
            NoticeResult::Unclear if repeat => {
                *phase = History::Handled;
                return true;
            }
            NoticeResult::Unclear => *phase = History::UnclearOnce,
            NoticeResult::DefiniteFailure if repeat => *phase = History::UnclearOnce,
            NoticeResult::DefiniteFailure => {
                self.0.remove(key);
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "approval_notice_history_test.rs"]
mod tests;
