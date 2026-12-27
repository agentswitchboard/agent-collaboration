//! One `codex app-server` of a managed account as a process: a task of its own owns it from
//! its start until nothing of it is left.
use crate::{ChildCommandSpec, ProcessGroupChild, ProcessGroupError};
use router_clock::RuntimeClock;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

/// How long a server may still work after it was told to end with its endpoint. The shared
/// server gets the same time.
const END_GRACE: Duration = crate::app_server_shutdown::APP_SERVER_GRACE_PERIOD;

/// What the process is asked to do. It only ever goes down this list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    Run,
    /// Finish the running turns, take no new one, and exit. This takes as long as they need.
    Finish,
    /// Exit now.
    End,
}

/// The process of one server, as those who may stop it hold it.
#[derive(Clone)]
pub(crate) struct CodexServerProcess {
    asked: watch::Sender<Asked>,
    gone: CancellationToken,
}

impl CodexServerProcess {
    /// Start the server. Its task is counted by `tasks`, and ends the server at once when
    /// `endpoint_stops`.
    pub(crate) fn start(
        command: &ChildCommandSpec,
        clock: Arc<dyn RuntimeClock>,
        tasks: &TaskTracker,
        endpoint_stops: CancellationToken,
    ) -> Result<Self, ProcessGroupError> {
        let mut command = command.command();
        let child = ProcessGroupChild::spawn_with_stderr_telemetry(&mut command, "managed_codex")?;
        let process = Self {
            asked: watch::Sender::new(Asked::Run),
            gone: CancellationToken::new(),
        };
        let asked = process.asked.subscribe();
        let gone = process.gone.clone().drop_guard();
        tasks.spawn(async move {
            own(child, asked, clock.as_ref(), endpoint_stops).await;
            drop(gone);
        });
        Ok(process)
    }

    fn ask(&self, wanted: Asked) {
        self.asked.send_if_modified(|asked| {
            let further = wanted > *asked;
            if further {
                *asked = wanted;
            }
            further
        });
    }

    pub(crate) fn finish_turns(&self) {
        self.ask(Asked::Finish);
    }

    pub(crate) fn end(&self) {
        self.ask(Asked::End);
    }

    /// Whether the process, and everything it had started in its group, is gone.
    pub(crate) fn is_gone(&self) -> bool {
        self.gone.is_cancelled()
    }

    pub(crate) async fn gone(&self) {
        self.gone.cancelled().await;
    }
}

/// Codex cuts its running turns off on a second SIGTERM, so it gets one, however often it is
/// asked to stop. After that only the end of its grace is left.
async fn own(
    mut child: ProcessGroupChild,
    mut asked: watch::Receiver<Asked>,
    clock: &dyn RuntimeClock,
    endpoint_stops: CancellationToken,
) {
    let mut told = false;
    let mut abandoned = false;
    let mut kill_at = None;
    let mut killed = false;
    loop {
        // Without anybody who holds the server, nobody could stop it later.
        let wanted = if abandoned || endpoint_stops.is_cancelled() {
            Asked::End
        } else {
            *asked.borrow_and_update()
        };
        if wanted > Asked::Run && !told {
            told = true;
            if let Err(error) = child.send_terminate() {
                tracing::warn!(%error, "a managed Codex server could not be told to stop");
            }
        }
        if wanted == Asked::End && kill_at.is_none() {
            kill_at = Some(clock.monotonic_now() + END_GRACE);
        }
        let grace_over = async {
            match kill_at {
                Some(at) if !killed => clock.sleep_until(at).await,
                Some(_) | None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            exited = child.wait() => {
                match exited {
                    Ok(status) => tracing::info!(%status, "a managed Codex server ended"),
                    Err(error) => tracing::warn!(%error, "a managed Codex server was lost"),
                }
                break;
            }
            () = grace_over => {
                killed = true;
                tracing::warn!("a managed Codex server did not end in time and is killed");
                let _already_gone = child.send_group_kill();
            }
            changed = asked.changed(), if wanted < Asked::End => abandoned = changed.is_err(),
            () = endpoint_stops.cancelled(), if wanted < Asked::End => {}
        }
    }
    // What the server started in its group does not outlive it. Usually nothing is left.
    let _nothing_left = child.send_group_kill();
}

#[cfg(test)]
#[path = "codex_server_process_test.rs"]
mod tests;
