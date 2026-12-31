//! Tells this Mac's gateways, which may have paused until the owner signs in, that a login
//! was just saved.

use std::path::Path;

use router_clock::RuntimeClock;
use switchboard_router_broker::{LoginReadyMarkerOutcome, write_person_login_ready};
use uuid::{NoContext, Timestamp, Uuid};

const STEP: &str = "write_login_ready_marker";

/// Never fails: the login is saved either way, and a paused gateway also tries again on its
/// own, only later. `router_root` is `None` when this user has no Router directory to find.
pub(super) fn announce_saved_login(router_root: Option<&Path>, clock: &dyn RuntimeClock) {
    let outcome = match router_root {
        Some(router_root) => write_person_login_ready(router_root, fresh_generation(clock)),
        None => LoginReadyMarkerOutcome::SkippedMissingBrokerDir,
    };
    match outcome {
        LoginReadyMarkerOutcome::Written => {
            tracing::info!(
                step = STEP,
                marker_action = "written",
                "gateways were told about the new Central login"
            );
        }
        LoginReadyMarkerOutcome::SkippedMissingBrokerDir => {
            tracing::info!(
                step = STEP,
                marker_action = "skipped_missing_broker_dir",
                "no Router has run here, so no gateway waits for the new Central login"
            );
        }
        LoginReadyMarkerOutcome::RefusedUnsafeDir => {
            tracing::warn!(
                step = STEP,
                marker_action = "refused_unsafe_dir",
                failure_kind = "unsafe_dir",
                "the Router's broker directory is not private, so gateways were not told about the new Central login"
            );
        }
        LoginReadyMarkerOutcome::IoError => {
            tracing::warn!(
                step = STEP,
                marker_action = "io_error",
                failure_kind = "io_error",
                "gateways could not be told about the new Central login"
            );
        }
    }
}

fn fresh_generation(clock: &dyn RuntimeClock) -> Uuid {
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    Uuid::new_v7(Timestamp::from_unix(NoContext, millis / 1_000, nanos))
}

#[cfg(test)]
#[path = "login_ready_marker_test.rs"]
mod tests;
