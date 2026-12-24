//! Allowed normal/build edges between workspace packages.
use super::{session_owner_layers, workspace_boundaries};

const LAYER_POLICY: [(&str, &[&str]); 79] = [
    workspace_boundaries::GROK_ACCOUNT_ADAPTER,
    workspace_boundaries::CURSOR_ACCOUNT_ADAPTER,
    workspace_boundaries::CREDENTIAL_CUSTODY,
    workspace_boundaries::CODEX_ACCOUNT_ADAPTER,
    workspace_boundaries::CLAUDE_ACCOUNT_ADAPTER,
    workspace_boundaries::ANTIGRAVITY_ACCOUNT_ADAPTER,
    workspace_boundaries::ACCOUNT_CONTRACTS,
    workspace_boundaries::ACCOUNT_MACHINES,
    workspace_boundaries::ACCOUNT_STORE,
    workspace_boundaries::ACCOUNT_CONTROLLER,
    ("switchboard-local-peer-auth", &[]),
    (
        "switchboard-router-broker",
        &[
            "central-person-link-client",
            "switchboard-session-registration",
            "central-link-protocol",
            "fleet-signin",
            "router-clock",
            "switchboard-local-peer-auth",
            "switchboard-machine-core-store",
            "switchboard-ticket-authority",
            "workspace-capability-ticket",
            "workspace-ids",
        ],
    ),
    ("workspace-capability-ticket", &[]),
    ("workspace-ids", &[]),
    // The native-only owner of each process's rustls provider: a leaf that only
    // native entrypoints and hosts depend on, never a Worker crate.
    ("switchboard-outbound-tls", &[]),
    (
        "workspace-model",
        &[
            "workspace-ids",
            "agent-automation",
            "collaboration-mail-protocol",
            "message-board",
        ],
    ),
    (
        "central-link-protocol",
        &[
            "approval-request-protocol",
            "fleet-identity-protocol",
            "fleet-rpc",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "central-tool-port",
        &["central-link-protocol", "workspace-ids", "workspace-model"],
    ),
    (
        "switchboard-coordination-ports",
        &[
            // The parent-session approval tools return Central's approval replies unchanged.
            "approval-request-protocol",
            "central-link-protocol",
            "central-tool-port",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "switchboard-workspace-ports",
        &["central-tool-port", "workspace-ids", "workspace-model"],
    ),
    (
        "central-person-link",
        &[
            "central-link-protocol",
            "fleet-identity-protocol",
            "fleet-rpc",
            "fleet-signin",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "central-link-call-composition",
        &[
            "approval-request-protocol",
            "fleet-approvals",
            "fleet-engine",
            "fleet-contracts",
            "fleet-machine-login",
            "workspace-ids",
            "central-engine-model",
            "central-link-protocol",
            "central-storage",
            "collaboration-central-core",
            "fleet-actor-identity",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-rpc",
            "fleet-runtime-ports",
            "fleet-signin",
        ],
    ),
    (
        "central-link-client",
        &[
            "central-link-protocol",
            "workspace-model",
            "workspace-ids",
            "router-clock",
        ],
    ),
    ("central-storage", &[]),
    ("state-machine-core", &[]),
    (
        "switchboard-run-gate",
        &[
            "approval-request-protocol",
            "state-machine-core",
            "workspace-ids",
        ],
    ),
    (
        "switchboard-approval-ports",
        &["approval-request-protocol", "workspace-ids"],
    ),
    (
        "switchboard-approval-holder",
        &[
            "approval-request-protocol",
            "state-machine-core",
            "switchboard-run-gate",
            "workspace-ids",
        ],
    ),
    (
        "switchboard-approval-custody",
        &[
            "approval-request-protocol",
            "router-clock",
            "state-machine-core",
            "switchboard-approval-holder",
            "switchboard-approval-ports",
            "switchboard-run-gate",
            "workspace-ids",
        ],
    ),
    (
        "switchboard-central-link",
        &[
            "central-link-client",
            "central-link-protocol",
            "router-clock",
            "state-machine-core",
            "switchboard-run-gate",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "switchboard-credentials-store",
        &[
            "router-clock",
            "sqlite-storage-maintenance",
            "workspace-ids",
        ],
    ),
    (
        "switchboard-machine-enrollment-store",
        &[
            "codex-router-secret-store",
            "router-clock",
            "state-machine-core",
            "switchboard-credentials-store",
            "switchboard-machine-enrollment",
        ],
    ),
    (
        "switchboard-message-system",
        &[
            "central-link-protocol",
            "central-tool-port",
            "switchboard-coordination-ports",
            "workspace-model",
            "router-clock",
            "switchboard-central-link",
            "switchboard-credentials-store",
            "switchboard-approval-custody",
            "switchboard-link-lease",
            "switchboard-machine-core-store",
            "switchboard-machine-enrollment",
            "switchboard-machine-enrollment-store",
            "switchboard-message-custody",
            "state-machine-core",
            // The ticket authority feed sink's session id (sessions/DEL-23).
            "workspace-ids",
        ],
    ),
    (
        "provider-session-machines",
        &[
            "state-machine-core",
            workspace_boundaries::HARNESS_CONTRACTS.0,
        ],
    ),
    workspace_boundaries::HARNESS_CONTRACTS,
    workspace_boundaries::HARNESS_SHARED_MECHANICS,
    (
        "central-engine-model",
        &["central-storage", "state-machine-core"],
    ),
    (
        "collaboration-central-core",
        &[
            "fleet-approvals",
            "fleet-engine",
            "fleet-mail",
            "fleet-request-log",
            "fleet-notices",
            "fleet-wakes",
            "fleet-schedules",
            "fleet-timer-policy",
            "agent-automation",
            "central-engine-model",
            "central-link-protocol",
            "central-person-link",
            "central-storage",
            "fleet-contracts",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-machine-login",
            "fleet-rpc",
            "fleet-runtime-ports",
            "fleet-runtime",
            "fleet-signin",
            "fleet-workspace-access",
            "fleet-workspace-directory",
            "message-board",
            "workspace-capability-ticket",
            "workspace-ids",
            "workspace-model",
            "workspace-rules",
        ],
    ),
    (
        "collaboration-central-tokio",
        &[
            "central-link-call-composition",
            "central-link-protocol",
            "central-storage",
            "collaboration-central-conformance",
            "collaboration-central-core",
            "fleet-contracts",
            "fleet-engine",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-mail",
            "fleet-rpc",
            "fleet-runtime-ports",
            "fleet-runtime",
            "fleet-signin",
            "fleet-storage-schema",
            "fleet-store-sqlx",
            "fleet-workspace-service",
            "router-clock",
            // Its test-support fixtures install the process TLS provider (optional, test-only).
            "switchboard-outbound-tls",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "collaboration-central-cloudflare",
        &[
            "central-engine-model",
            "central-link-call-composition",
            "central-link-protocol",
            "central-storage",
            "collaboration-central-core",
            "fleet-actor-identity",
            "fleet-approvals",
            "fleet-contracts",
            "fleet-engine",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-machine-login",
            "fleet-mail",
            "fleet-rpc",
            "fleet-runtime-ports",
            "fleet-runtime",
            "fleet-signin",
            "fleet-storage-schema",
            // The test-support keep-warm storage cases drive its service (wakes/DEL-02).
            "fleet-wakes",
            "fleet-workspace-service",
            "message-board",
            "sqlx-durable-object",
            "sqlx-durable-object-core",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "fleet-runtime",
        &[
            "central-engine-model",
            "central-storage",
            "fleet-contracts",
            "fleet-identity-protocol",
            "fleet-runtime-ports",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "fleet-workspace-access",
        &[
            "central-storage",
            "fleet-contracts",
            "fleet-runtime",
            "fleet-runtime-ports",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    ("fleet-engine", workspace_boundaries::ENGINE_EDGES),
    (
        "fleet-request-log",
        &[
            "central-storage",
            "fleet-lent-transaction",
            "fleet-runtime",
            "fleet-runtime-ports",
            "workspace-model",
        ],
    ),
    (
        "fleet-signin",
        &[
            "approval-request-protocol",
            "central-storage",
            "fleet-contracts",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-runtime",
            "fleet-runtime-ports",
            "state-machine-core",
            "workspace-ids",
            // The revocation feed decodes membership roles through the one resolver (DEL-23).
            "workspace-model",
            // Ticket admission: the feed frames, the shared v1 decoder, and the read principal
            // sign-in alone may mint (DEL-23, BD5).
            "central-link-protocol",
            "switchboard-session-ports",
            "workspace-capability-ticket",
        ],
    ),
    (
        "fleet-actor-identity",
        &[
            "central-engine-model",
            "central-storage",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-machine-login",
            "fleet-runtime-ports",
            "fleet-signin",
            "workspace-ids",
            // Membership codes decoded at reattachment (DEL-04).
            "workspace-model",
        ],
    ),
    (
        "fleet-machine-login",
        &[
            "central-storage",
            "fleet-contracts",
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-runtime-ports",
            "fleet-signin",
            "message-board",
            "state-machine-core",
            "workspace-ids",
        ],
    ),
    (
        workspace_boundaries::LENT_TRANSACTION,
        &["fleet-identity-protocol"],
    ),
    ("fleet-storage-schema", &[]),
    (
        "fleet-store-sqlx",
        &["central-storage", "fleet-runtime-ports"],
    ),
    (
        "workspace-rules",
        &["workspace-model", "central-storage", "state-machine-core"],
    ),
    ("router-clock", &[]),
    ("node-test-fixture", &[]),
    ("ui-preference-store", &[]),
    ("sqlite-storage-maintenance", &[]),
    ("codex-router-quota", &[]),
    ("codex-router-selection", &["codex-router-quota"]),
    (
        "codex-router-proxy",
        &["codex-router-quota", "codex-router-selection"],
    ),
    (
        "codex-router-quota-service",
        &[
            "codex-router-quota",
            "codex-router-selection",
            "codex-router-proxy",
        ],
    ),
    ("agent-collaboration-tui", &[]),
    (
        "agent-router-quota-tui",
        &["codex-router-quota-service", "agent-collaboration-tui"],
    ),
    ("collaboration-contracts", &[]),
    ("vendor-protocol", &[]),
    (
        "acp-provider-adapters",
        &[
            "acp-client-runtime",
            "provider-session-machines",
            "vendor-protocol",
        ],
    ),
    (
        "acp-client-runtime",
        &[
            "approval-request-protocol",
            "switchboard-approval-ports",
            "workspace-ids",
            "vendor-protocol",
            "state-machine-core",
            "provider-session-machines",
            "router-clock",
            // The ACP projection fills the read contract's item body (session-stream/DEL-12).
            "switchboard-session-payloads",
            workspace_boundaries::HARNESS_CONTRACTS.0,
            workspace_boundaries::HARNESS_SHARED_MECHANICS.0,
        ],
    ),
    (
        "collaboration-runtime",
        &[
            "collaboration-contracts",
            "provider-session-machines",
            "workspace-model",
            "sqlite-storage-maintenance",
            "router-clock",
        ],
    ),
    (
        "collaboration-service",
        &[
            "central-tool-port",
            "switchboard-coordination-ports",
            "switchboard-workspace-ports",
            "collaboration-contracts",
            "collaboration-runtime",
            "router-clock",
            "state-machine-core",
        ],
    ),
    (
        "agent-session-inventory",
        &[
            "node-test-fixture",
            "collaboration-contracts",
            "collaboration-runtime",
            "collaboration-service",
            // Its test-support fixtures install the process TLS provider (optional, test-only).
            "switchboard-outbound-tls",
        ],
    ),
    (
        "agent-session-tui",
        &[
            "ui-preference-store",
            "agent-session-inventory",
            "agent-collaboration-tui",
            "collaboration-contracts",
            "collaboration-runtime",
            "collaboration-service",
        ],
    ),
    (
        "agent-collaboration",
        &[
            "agent-session-inventory",
            "agent-session-tui",
            "agent-collaboration-tui",
            "collaboration-contracts",
            "collaboration-runtime",
            "collaboration-service",
            // Its binaries install the post-quantum TLS provider first.
            "switchboard-outbound-tls",
        ],
    ),
    session_owner_layers::SESSION_REGISTRATION,
    session_owner_layers::SESSION_READ_SERVICE,
    session_owner_layers::SESSION_COMMAND_SERVICE,
    // The Mac's ticket authority receiver (sessions/DEL-23): it applies Central's feed with
    // sign-in's shared receiver and admission, mirrors it into the read service's release
    // barrier, and is the machine link's feed sink.
    (
        "switchboard-ticket-authority",
        &[
            "central-link-protocol",
            "fleet-runtime-ports",
            "fleet-signin",
            "router-clock",
            "switchboard-central-link",
            "switchboard-session-read-service",
            "workspace-ids",
        ],
    ),
    // The Router's session log store saves DEL-11's typed items; it sits below the session hub.
    (
        "switchboard-session-log",
        &["switchboard-session-payloads", "workspace-ids"],
    ),
    // The read contract's version policy sits directly above the types it downgrades.
    (
        "switchboard-session-read-version",
        &["switchboard-session-payloads"],
    ),
    (
        "switchboard-rex-delivery",
        &[
            "router-clock",
            "switchboard-message-custody",
            "workspace-ids",
        ],
    ),
    (
        "codex-router-host",
        &[
            "switchboard-account-contracts",
            "switchboard-account-store",
            "switchboard-account-controller",
            "codex-account-adapter",
            // The Host wires the Claude, Grok and Cursor adapters and composes their custody.
            "claude-account-adapter",
            // The Host wires the Antigravity adapter over the same custody.
            "antigravity-account-adapter",
            "grok-account-adapter",
            "cursor-account-adapter",
            "switchboard-credential-custody",
            "switchboard-rex-delivery",
            "switchboard-router-broker",
            "switchboard-machine-core-store",
            "switchboard-approval-custody",
            "switchboard-approval-ports",
            "switchboard-credentials-store",
            "switchboard-message-system",
            "switchboard-session-registration",
            // The Host makes the read release barrier and the machine link's ticket authority
            // receiver that drives it (sessions/DEL-23).
            "switchboard-session-read-service",
            // The Host wires the command owner's agent and Central ports (session-stream/DEL-15),
            // whose calls name the log's session keys and events and the payloads' turn and
            // item types.
            "switchboard-session-command-service",
            "switchboard-session-log",
            "switchboard-session-payloads",
            "switchboard-ticket-authority",
            "switchboard-coordination-ports",
            "workspace-ids",
            "acp-client-runtime",
            "acp-provider-adapters",
            "router-clock",
            "state-machine-core",
            "provider-session-machines",
            "collaboration-contracts",
            "collaboration-runtime",
            "collaboration-service",
        ],
    ),
    (
        "codex-router-cli",
        &[
            "switchboard-account-contracts",
            "switchboard-account-store",
            "switchboard-account-controller",
            "codex-account-adapter",
            // The enroll and enrollment-status commands compose the machine identity and the enrollment store.
            "switchboard-credentials-store",
            // The enroll and enrollment-status commands compose the machine identity and the enrollment store.
            "switchboard-machine-enrollment-store",
            // The central serve composition root owns the two listeners and clock.
            "collaboration-central-core",
            "collaboration-central-tokio",
            "router-clock",
            // The quota composition root wires its preference adapter to this leaf store.
            "ui-preference-store",
            "codex-router-quota-service",
            "agent-router-quota-tui",
            "agent-collaboration-tui",
            "codex-router-host",
            "codex-router-proxy",
            "codex-router-selection",
            "collaboration-runtime",
            "collaboration-service",
            // Every entry installs the post-quantum TLS provider first.
            "switchboard-outbound-tls",
        ],
    ),
];

pub(super) fn layer_policy() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    LAYER_POLICY
        .into_iter()
        .chain(workspace_boundaries::SESSION_READ_CRATES)
        .chain(workspace_boundaries::FLEET_PURE_CRATES)
        .chain(workspace_boundaries::TIMER_CRATES)
        .chain([
            workspace_boundaries::APPROVALS_LAYER,
            workspace_boundaries::MAIL_LAYER,
            workspace_boundaries::NOTICES_LAYER,
            workspace_boundaries::DIRECTORY_LAYER,
        ])
}

#[cfg(test)]
#[path = "approval_custody_policy_test.rs"]
mod approval_custody_policy_tests;
