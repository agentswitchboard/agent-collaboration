//! A client outside the workspace graph that names one type from each session read crate.

use switchboard_session_calls::{LoadResponse, SessionReadEnding};
use switchboard_session_payloads::LoadState;
use switchboard_session_ports::VerifiedReadPrincipal;

/// The refusal a client receives for any load it may not see.
#[must_use]
pub fn refused_load() -> LoadResponse {
    LoadResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

/// Whether a load reply says the session is ready to follow live.
#[must_use]
pub fn load_is_ready(reply: &LoadResponse) -> bool {
    matches!(
        reply,
        LoadResponse::Ok { body, .. } if body.state == LoadState::Loaded
    )
}

/// The verified person behind a read.
#[must_use]
pub fn reader_person(principal: &VerifiedReadPrincipal) -> &str {
    principal.person_id().as_str()
}
