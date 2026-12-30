//! Claude Code's owner-local session registry and peer socket transport.
mod claude_code_peer_socket;
mod claude_code_session_registry;
mod native_claude_job_reader;
mod peer_session_census;
mod registry_process_start;
mod run_session_observation;
pub use native_claude_job_reader::{
    NativeClaudeBackgroundJob, NativeClaudeJobInventory, NativeClaudeJobReadError,
    NativeClaudeJobReader,
};
pub use peer_session_census::{PeerCensusAnswer, PeerCensusOutcome, PeerSessionCensus};

pub use claude_code_peer_socket::{
    ClaudeCodePeerSocket, PeerSocketUnsentCause, PeerSocketWriteOutcome,
};
pub use claude_code_session_registry::{
    ClaudeCodeSessionRegistry, ClaudeRunSessionObservation, PeerClaim, PeerRegistryError,
    PeerSessionInventory, PeerSessionLookup, PeerSessionRecord, PeerSessionStatus,
    PeerSessionSummary,
};
