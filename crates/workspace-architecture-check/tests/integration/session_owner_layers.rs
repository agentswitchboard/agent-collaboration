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
        // The session log's single writer forces each batch before the hub applies it.
        "switchboard-session-log",
        // The writer turns owner turn facts into the log's typed turn ids, and the typed item
        // view stamps the read contract's item (session-stream/DEL-12).
        "switchboard-session-payloads",
        "switchboard-session-store",
        // Central's registration binds the session log's workspace (D43).
        "workspace-ids",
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
