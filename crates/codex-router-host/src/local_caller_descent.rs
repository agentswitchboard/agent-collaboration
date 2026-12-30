//! Connect the local listener to this Mac's process inspector and Claude registry.
mod observed_values;
use claude_code_peer_messaging::ClaudeCodeSessionRegistry;
use collaboration_mcp::{
    LocalCallers, LocalPeerObserver, LookPlace, ObservedAncestor, ObservedConnection,
};
use observed_values::{claim, signature};
use router_clock::RuntimeClock;
use std::{future::Future, net::SocketAddr, pin::Pin, sync::Arc};
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim as Claim, ObservedProcessSignature as Signature, ObservedRunKey as Run,
};
use switchboard_local_peer_auth::{self as mac, ProgramRun};
use tokio::task::spawn_blocking;

pub(crate) fn local_callers(
    clock: Arc<dyn RuntimeClock>,
    claude_sessions: Arc<ClaudeCodeSessionRegistry>,
) -> LocalCallers {
    LocalCallers::with_peer_observer(Arc::new(ProgramsOfThisMac { claude_sessions }), clock)
}
struct ProgramsOfThisMac {
    claude_sessions: Arc<ClaudeCodeSessionRegistry>,
}
type Lookup<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn program(run: Run) -> ProgramRun {
    ProgramRun::new(run.process, run.started_seconds, run.started_microseconds)
}

fn inspect(connection: mac::LoopbackConnection) -> Result<ObservedConnection, mac::CallerUnknown> {
    let run = mac::program_holding(&connection)?;
    let above = mac::ancestry(run)?;
    let key = Run {
        process: run.process_id(),
        started_seconds: run.started_seconds(),
        started_microseconds: run.started_microseconds(),
    };
    let ancestors = above
        .programs
        .into_iter()
        .map(|p| ObservedAncestor {
            process: p.process,
            name: p.name,
            file: p.file,
            is_of_this_user: p.is_of_this_user,
        })
        .collect();
    Ok(ObservedConnection::from_ancestry(
        key,
        ancestors,
        above.reaches_the_top,
    ))
}

fn sibling_live(pid: u32, start: Option<u64>) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(|pid| mac::process_run(pid).ok().flatten())
        .is_some_and(|run| start.is_none_or(|seconds| seconds == run.started_seconds()))
}

impl LocalPeerObserver for ProgramsOfThisMac {
    fn inspect_connection(
        &self,
        caller: SocketAddr,
        listener: SocketAddr,
        place: LookPlace,
    ) -> Lookup<'_, ObservedConnection> {
        Box::pin(async move {
            let task = spawn_blocking(move || {
                let _place = place;
                inspect(mac::LoopbackConnection { caller, listener })
            });
            match task.await {
                Ok(Ok(peer)) => peer,
                Ok(Err(error)) => ObservedConnection::unknown(error.to_string()),
                Err(_) => ObservedConnection::unknown("process inspection stopped".into()),
            }
        })
    }

    fn process_signature(&self, run: Run) -> Lookup<'_, Result<Signature, String>> {
        Box::pin(async move {
            spawn_blocking(move || mac::process_signature(program(run)))
                .await
                .map_err(|_| "signature inspection stopped".to_owned())?
                .map(signature)
                .map_err(|e| e.to_string())
        })
    }

    fn lookup_claude_session(&self, run: Run) -> Lookup<'_, Claim> {
        let registry = self.claude_sessions.clone();
        Box::pin(async move {
            spawn_blocking(move || {
                let Ok(pid) = u32::try_from(run.process) else {
                    return Claim::PidMismatch;
                };
                claim(registry.observe_run_session(pid, run.started_seconds, sibling_live))
            })
            .await
            .unwrap_or(Claim::Unreadable)
        })
    }

    fn is_run_alive(&self, run: Run) -> Lookup<'_, bool> {
        Box::pin(async move {
            spawn_blocking(move || mac::run_is_alive(program(run)).unwrap_or(false))
                .await
                .unwrap_or(false)
        })
    }
}
