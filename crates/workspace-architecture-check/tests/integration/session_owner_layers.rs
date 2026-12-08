//! Direct dependencies for the Mac session registration, store, and event owners.

pub(super) const SESSION_STORE: (&str, &[&str]) = (
    "switchboard-session-store",
    &[
        "collaboration-protocol",
        "sqlite-storage-maintenance",
        "switchboard-credentials-store",
        // Registration rows persist canonical machine, Central session, and workspace IDs.
        "workspace-ids",
    ],
);
pub(super) const SESSION_EVENTS: (&str, &[&str]) = (
    "switchboard-session-events",
    &[
        "collaboration-contracts",
        "collaboration-protocol",
        "message-board",
        "router-clock",
        "session-event-model",
        // The typed item view stamps the read contract's item (session-stream/DEL-12).
        "switchboard-session-payloads",
        "switchboard-session-store",
    ],
);
pub(super) const SESSION_REGISTRATION: (&str, &[&str]) = (
    "switchboard-session-registration",
    &[
        "central-link-protocol",
        "collaboration-protocol",
        "codex-router-secret-store",
        "fleet-identity-protocol",
        "router-clock",
        "switchboard-approval-custody",
        "switchboard-credentials-store",
        "switchboard-message-system",
        "switchboard-session-store",
        "workspace-ids",
    ],
);
