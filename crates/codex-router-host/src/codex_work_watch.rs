//! Hears on one account's Codex server when work ends there, whoever had started it: also a
//! person in a terminal. Codex tells its limits only to those who follow a thread, and asks
//! them its questions too. Everyone hears the state of every thread, and that is enough.
use crate::{HarnessAccountsRuntime, codex_server_process::CodexServerProcess};
use codex_account_adapter::wire::{TurnError, login_refused};
use codex_native_integration::{
    NativeConnectionError, NativeOperation, NativePayloadSchemas, NativeProtocolConnection,
};
use router_clock::RuntimeClock;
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
        let mut at_work = BTreeMap::<String, u64>::new();
        let mut next_read = self.clock.monotonic_now().after(READ_DURING_WORK);
        loop {
            let message = tokio::select! {
                biased;
                message = server.next_message() => message,
                () = self.clock.sleep_until(next_read), if !at_work.is_empty() => {
                    self.want(UsageReadReason::Work);
                    next_read = self.clock.monotonic_now().after(READ_DURING_WORK);
                    continue;
                }
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => return error,
            };
            let Some(changed) = status_change(message) else {
                continue;
            };
            let sign_ins = self.accounts.controller().sign_in_count(self.profile);
            match changed.status {
                ThreadStatus::Active => {
                    if at_work.is_empty() {
                        next_read = self.clock.monotonic_now().after(READ_DURING_WORK);
                    }
                    at_work.entry(changed.thread).or_insert(sign_ins);
                }
                ThreadStatus::SystemError => {
                    let began_with = at_work.remove(&changed.thread).unwrap_or(sign_ins);
                    let error = self.last_error(&mut server, &changed.thread).await;
                    self.turn_failed(began_with, error).await;
                }
                ThreadStatus::Rest => {
                    at_work.remove(&changed.thread);
                    self.want(UsageReadReason::Work);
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
        if !error.as_ref().is_some_and(login_refused) {
            self.want(UsageReadReason::Refusal);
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

fn status_change(message: Value) -> Option<StatusChanged> {
    if message.get("method")?.as_str()? != "thread/status/changed" {
        return None;
    }
    StatusChanged::deserialize(message.get("params")?).ok()
}
