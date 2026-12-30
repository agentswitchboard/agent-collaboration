//! Hears on one account's Codex server when work ends there, whoever had started it: also a
//! person in a terminal. Codex tells its limits only to those who follow a thread, and asks
//! them its questions too. Everyone hears the state of every thread, and that is enough.
use crate::{HarnessAccountsRuntime, codex_server_process::CodexServerProcess};
use codex_account_adapter::wire::{TurnError, login_refused};
use codex_native_integration::{
    NativeConnectionError, NativeOperation, NativePayloadSchemas, NativeProtocolConnection,
};
use router_clock::{ClockInstant, RuntimeClock};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId, DoorEpoch};
use switchboard_account_controller::UsageReadReason;

/// A long turn uses up an account before it ends.
const READ_DURING_WORK: Duration = Duration::from_secs(300);
/// How long a lost connection waits before it is opened again.
const CONNECT_AGAIN: Duration = Duration::from_secs(1);

pub(crate) struct CodexWorkWatch {
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) profile: AccountProfileId,
    pub(crate) epoch: DoorEpoch,
    pub(crate) server_account: Option<uuid::Uuid>,
    pub(crate) socket: PathBuf,
    pub(crate) schemas: Arc<NativePayloadSchemas>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
}

#[derive(Deserialize)]
struct StatusChanged {
    #[serde(rename = "threadId")]
    thread: String,
    status: ThreadStatus,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ThreadStatus {
    Active,
    SystemError,
    #[serde(other)]
    Rest,
}

#[derive(Deserialize)]
struct LastTurns {
    data: Vec<LastTurn>,
}

#[derive(Deserialize)]
struct LastTurn {
    #[serde(default)]
    error: Option<TurnError>,
}

impl CodexWorkWatch {
    /// Watch until the server is gone.
    pub(crate) async fn run(self, process: &CodexServerProcess) {
        if !account_server(self.profile, self.server_account) {
            process.gone().await;
            return;
        }
        let watching = async {
            loop {
                let lost = self.follow().await;
                tracing::debug!(%lost, "the watch on a Codex account's server starts again");
                self.clock.sleep_for(CONNECT_AGAIN).await;
                // Work may have ended meanwhile.
                self.want(UsageReadReason::Work);
            }
        };
        tokio::select! {
            biased;
            () = process.gone() => {}
            () = watching => {}
        }
    }

    fn want(&self, reason: UsageReadReason) {
        let controller = self.accounts.controller();
        controller.want_usage_read(self.profile, AccountHarnessKind::Codex, reason);
    }

    async fn follow(&self) -> NativeConnectionError {
        let mut server = match NativeProtocolConnection::connect(&self.socket).await {
            Ok(server) => server,
            Err(error) => return error,
        };
        // Each thread at work, with the login its turn began with.
        let mut work = ActiveThreads::default();
        loop {
            let message = tokio::select! {
                biased;
                () = self.clock.sleep_until(work.next_read.unwrap_or(ClockInstant::ZERO)), if work.next_read.is_some() => {
                    self.want(work.periodic(self.clock.monotonic_now()));
                    continue;
                }
                message = server.next_message() => message,
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => return error,
            };
            match work.observe(
                message,
                self.accounts.controller().sign_in_count(self.profile),
                self.clock.monotonic_now(),
            ) {
                WatchAction::None => {}
                WatchAction::Read(reason) => self.want(reason),
                WatchAction::CheckError { thread, began_with } => {
                    let error = self.last_error(&mut server, &thread).await;
                    self.turn_failed(began_with, error).await;
                }
            }
        }
    }

    async fn last_error(
        &self,
        server: &mut NativeProtocolConnection,
        thread: &str,
    ) -> Option<TurnError> {
        let last = json!({
            "threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"summary"
        });
        let turns = server
            .request_validated(&self.schemas, NativeOperation::ListTurns, last)
            .await
            .ok()?;
        let turns: LastTurns = serde_json::from_value(turns).ok()?;
        turns.data.into_iter().next()?.error
    }

    async fn turn_failed(&self, sign_ins: u64, error: Option<TurnError>) {
        if let Some(reason) = usage_after_system_error(error.as_ref()) {
            self.want(reason);
            return;
        }
        let refused = self
            .accounts
            .controller()
            .login_refused(self.profile, self.epoch, sign_ins)
            .await;
        if let Err(error) = refused {
            tracing::warn!(%error, "a refused Codex login was not recorded");
        }
    }
}

// A typed login refusal fences the login instead. A missing turn record never
// hides a system error, even when the provider reports no specific limit.
fn usage_after_system_error(error: Option<&TurnError>) -> Option<UsageReadReason> {
    (!error.is_some_and(login_refused)).then_some(UsageReadReason::Refusal)
}

fn status_change(message: Value) -> Option<StatusChanged> {
    if message.get("method")?.as_str()? != "thread/status/changed" {
        return None;
    }
    StatusChanged::deserialize(message.get("params")?).ok()
}

fn account_server(profile: AccountProfileId, server_account: Option<uuid::Uuid>) -> bool {
    server_account == Some(profile.as_uuid())
}

#[derive(Default)]
struct ActiveThreads {
    sign_ins: BTreeMap<String, u64>,
    next_read: Option<ClockInstant>,
}

#[derive(Debug, PartialEq, Eq)]
enum WatchAction {
    None,
    Read(UsageReadReason),
    CheckError { thread: String, began_with: u64 },
}

impl ActiveThreads {
    fn periodic(&mut self, now: ClockInstant) -> UsageReadReason {
        self.next_read = Some(now.after(READ_DURING_WORK));
        UsageReadReason::Work
    }
    fn observe(&mut self, message: Value, sign_ins: u64, now: ClockInstant) -> WatchAction {
        if message.get("method").and_then(Value::as_str) == Some("account/rateLimits/updated")
            && message
                .pointer("/params/rateLimits")
                .is_some_and(Value::is_object)
        {
            return WatchAction::Read(UsageReadReason::Refusal);
        }
        let Some(changed) = status_change(message) else {
            return WatchAction::None;
        };
        match changed.status {
            ThreadStatus::Active => {
                if self.sign_ins.is_empty() {
                    self.next_read = Some(now.after(READ_DURING_WORK));
                }
                self.sign_ins.entry(changed.thread).or_insert(sign_ins);
                WatchAction::None
            }
            ThreadStatus::SystemError | ThreadStatus::Rest => {
                let began_with = self.sign_ins.remove(&changed.thread).unwrap_or(sign_ins);
                if self.sign_ins.is_empty() {
                    self.next_read = None;
                }
                if matches!(changed.status, ThreadStatus::SystemError) {
                    WatchAction::CheckError {
                        thread: changed.thread,
                        began_with,
                    }
                } else {
                    WatchAction::Read(UsageReadReason::Work)
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "codex_work_watch_test.rs"]
mod tests;
