//! Direct dependencies for the Mac session registration, store, and event owners.

pub(super) const SESSION_STORE_CONTRACTS: (&str, &[&str]) = (
    "switchboard-session-store-contracts",
    &["collaboration-protocol", "workspace-ids"],
);

pub(super) const SESSION_STORE: (&str, &[&str]) = (
    "switchboard-session-store",
    &[
        "collaboration-protocol",
        "sqlite-storage-maintenance",
        // The store applies the D232 lease machine before persisting a transition.
        "state-machine-core",
        "switchboard-credentials-store",
        SESSION_STORE_CONTRACTS.0,
        "switchboard-session-account-switch",
        "switchboard-session-payloads",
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
        // The life of a save is a declared state machine.
        "state-machine-core",
        // The session log's single writer forces each batch before the hub applies it.
        "switchboard-session-log",
        // The writer turns owner turn facts into the log's typed turn ids, and the typed item
        // view stamps the read contract's item (session-stream/DEL-12).
        "switchboard-session-payloads",
        // Central's registration binds the session log's workspace (D43).
        "workspace-ids",
    ],
);
/// The Router's in-process read service (session-stream/DEL-14, M20): it implements the read
/// port over the session log's one writer, above the hub and below the Host that assembles it.
pub(super) const SESSION_READ_SERVICE: (&str, &[&str]) = (
    "switchboard-session-read-service",
    &[
        "router-clock",
        "switchboard-session-calls",
        // The writer's atomic join, pinned reads and search.
        "switchboard-session-events",
        "switchboard-session-log",
        "switchboard-session-payloads",
        "switchboard-session-ports",
        "workspace-ids",
    ],
);
/// The Router's command owner (session-stream/DEL-15, M19, M21): it implements the command port
/// over the session log's one writer, reuses the read service's admission and revocation gate,
/// and reaches the agent and Central only through its own ports, which the Host implements.
pub(super) const SESSION_COMMAND_SERVICE: (&str, &[&str]) = (
    "switchboard-session-command-service",
    &[
        // Native account effects behind the portable switch machine.
        "switchboard-session-account-switch",
        "acp-provider-adapters",
        "codex-native-integration",
        "codex-router-core",
        "codex-router-state",
        "router-clock",
        "state-machine-core",
        "switchboard-session-calls",
        // The writer's receipt events, body store and command indexes.
        "switchboard-session-events",
        "switchboard-session-log",
        "switchboard-session-payloads",
        "switchboard-session-ports",
        // Session lookup, the workspace permission check and the revocation gate (D43, R70).
        "switchboard-session-read-service",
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
        // Production adapters for ReadSessionDirectory and ApprovalWaitDisclosure (mac-cutover/DEL-15).
        "switchboard-session-read-service",
        "switchboard-session-store",
        SESSION_STORE_CONTRACTS.0,
        "workspace-ids",
    ],
);
