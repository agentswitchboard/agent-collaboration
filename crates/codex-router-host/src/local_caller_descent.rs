//! Asks macOS which program calls the tool listener for this Mac, and which programs started it.

use collaboration_mcp::{CallerDescent, LocalCallers, LookPlace};
use router_clock::RuntimeClock;
use std::{future::Future, net::SocketAddr, pin::Pin, sync::Arc};
use switchboard_harness_baseline::{RouterDescent, RunningProgram, router_descent};
use switchboard_local_peer_auth::{CallerUnknown, LoopbackConnection, ancestry, program_holding};

/// The callers of the tool listener for this Mac, told apart by the programs above them.
pub(crate) fn local_callers(clock: Arc<dyn RuntimeClock>) -> LocalCallers {
    LocalCallers::new(Arc::new(ProgramsOfThisMac), clock)
}

struct ProgramsOfThisMac;

impl CallerDescent for ProgramsOfThisMac {
    fn of_connection(
        &self,
        caller: SocketAddr,
        listener: SocketAddr,
        place: LookPlace,
    ) -> Pin<Box<dyn Future<Output = RouterDescent> + Send + '_>> {
        let look = tokio::task::spawn_blocking(move || {
            let looked = look(LoopbackConnection { caller, listener });
            drop(place);
            looked
        });
        Box::pin(async move {
            let unknown = |why: String| RouterDescent::Unknown { why };
            match look.await {
                Ok(looked) => looked.unwrap_or_else(|error| unknown(error.to_string())),
                Err(error) => unknown(error.to_string()),
            }
        })
    }
}

fn look(connection: LoopbackConnection) -> Result<RouterDescent, CallerUnknown> {
    let above = ancestry(program_holding(&connection)?)?;
    let programs: Vec<_> = above
        .programs
        .iter()
        .map(|program| RunningProgram {
            process: program.process,
            name: &program.name,
            file: program.file.as_deref(),
            is_of_this_user: program.is_of_this_user,
        })
        .collect();
    Ok(router_descent(&programs, above.reaches_the_top))
}
