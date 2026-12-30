//! Protocol adapter for one app-server connection per owner. No process or account selection.
mod approvals;
mod lifecycle;
mod projection;
mod provider;
pub mod runtime;
mod server_lookup;
mod session;

pub use approvals::reply_slots::{CodexApprovalHarness, CodexScope};
pub use lifecycle::capabilities;
pub use provider::CodexAppServerHarnessProvider;
#[cfg(unix)]
pub use server_lookup::UnixConnector;
pub use server_lookup::{
    AppServerLiveness, ByteStream, CodexServer, CodexServerLookup, CodexServerRequest,
    CodexServerUnavailable, ConnectFuture, ConnectionInputs, CreationClaim, EmptyClaim,
    LegacyTurnOwner, LookupFuture, SessionMcpServer, SocketConnector,
};
pub use session::session_machines;
