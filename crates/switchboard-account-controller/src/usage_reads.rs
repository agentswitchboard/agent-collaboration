//! When the usage of an account is read. The end of a turn is a reason to read, and so is a
//! limit that its program reports. A read can start a program, so an account has at most
//! one at a time, and pauses in between.
use router_clock::ClockInstant;
use std::{collections::BTreeMap, time::Duration};
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UsageReadReason {
    /// A turn ended, or one still runs. It can wait until the pause is over.
    Work,
    /// The program reported a limit or a broken turn. It does not wait for the pause.
    Refusal,
}

/// Claude names its limits itself while a turn runs, and each read starts a program.
pub(crate) const fn pause_between_reads(harness: AccountHarnessKind) -> Duration {
    match harness {
        AccountHarnessKind::Claude => Duration::from_secs(300),
        AccountHarnessKind::Codex
        | AccountHarnessKind::Antigravity
        | AccountHarnessKind::GrokBuild
        | AccountHarnessKind::Cursor => Duration::from_secs(60),
    }
}

#[derive(Debug, Default)]
struct AccountReads {
    running: bool,
    last_ended: Option<ClockInstant>,
    /// The account's harness decides the pause.
    wanted: Option<(UsageReadReason, AccountHarnessKind)>,
}

impl AccountReads {
    /// `None` while nothing is wanted, or a read runs: what comes meanwhile waits for its end.
    fn due_at(&self) -> Option<ClockInstant> {
        let (reason, harness) = self.wanted.filter(|_| !self.running)?;
        Some(match (reason, self.last_ended) {
            (UsageReadReason::Refusal, _) | (UsageReadReason::Work, None) => ClockInstant::ZERO,
            (UsageReadReason::Work, Some(ended)) => ended.after(pause_between_reads(harness)),
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct UsageReads(BTreeMap<AccountProfileId, AccountReads>);

impl UsageReads {
    /// Read the account as soon as it may be read. A reason is never dropped, and a more
    /// urgent one replaces a waiting one.
    pub(crate) fn want(
        &mut self,
        id: AccountProfileId,
        harness: AccountHarnessKind,
        reason: UsageReadReason,
    ) {
        let account = self.0.entry(id).or_default();
        let reason = account
            .wanted
            .map_or(reason, |(prior, _)| prior.max(reason));
        account.wanted = Some((reason, harness));
    }

    /// Whether the caller may read now. The read answers everything that was wanted before it.
    pub(crate) fn begin(&mut self, id: AccountProfileId) -> bool {
        let account = self.0.entry(id).or_default();
        if account.running {
            return false;
        }
        account.running = true;
        account.wanted = None;
        true
    }

    pub(crate) fn ended(&mut self, id: AccountProfileId, now: ClockInstant) {
        let account = self.0.entry(id).or_default();
        account.running = false;
        account.last_ended = Some(now);
    }

    pub(crate) fn is_paused(
        &self,
        id: AccountProfileId,
        harness: AccountHarnessKind,
        now: ClockInstant,
    ) -> bool {
        self.0
            .get(&id)
            .and_then(|account| account.last_ended)
            .is_some_and(|ended| now < ended.after(pause_between_reads(harness)))
    }

    /// The accounts to read now, or when the next one is due.
    pub(crate) fn due(
        &self,
        now: ClockInstant,
    ) -> Result<Vec<AccountProfileId>, Option<ClockInstant>> {
        let waiting = || {
            self.0
                .iter()
                .filter_map(|(id, account)| Some((*id, account.due_at()?)))
        };
        let due: Vec<_> = waiting()
            .filter(|(_, at)| *at <= now)
            .map(|(id, _)| id)
            .collect();
        if due.is_empty() {
            Err(waiting().map(|(_, at)| at).min())
        } else {
            Ok(due)
        }
    }
}

#[cfg(test)]
#[path = "usage_reads_test.rs"]
mod tests;
