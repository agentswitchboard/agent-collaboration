//! Protocol adapter for one app-server connection per owner. No process or account selection.
mod approvals;
mod lifecycle;
mod projection;
mod provider;
mod server_lookup;
mod session;

pub use approvals::reply_slots::{CodexApprovalHarness, CodexScope};
pub use provider::CodexAppServerHarnessProvider;
#[cfg(unix)]
pub use server_lookup::UnixConnector;
pub use server_lookup::{
    AppServerLiveness, ByteStream, CodexServer, CodexServerLookup, CodexServerRequest,
    CodexServerUnavailable, ConnectFuture, ConnectionInputs, CreationClaim, EmptyClaim,
    LookupFuture, SocketConnector, StdioBridge,
};
pub use session::session_machines;
