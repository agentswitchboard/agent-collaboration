use central_engine_model::Transition;

const fn edge(
    from: &'static str,
    event: &'static str,
    to: &'static str,
    terminal: bool,
) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal,
    }
}

/// Every edge the session machine can take. Enrollment loss leaves a session
/// detached and recoverable via `reattach` (or terminally revocable); explicit
/// permanent End and owner revocation remain terminal and irreversible.
pub(crate) const TRANSITIONS: &[Transition] = &[
    edge("missing", "register", "active", false),
    edge("missing", "end", "missing", false),
    edge("missing", "revoke", "missing", false),
    edge("active", "register", "active", false),
    edge("active", "confirm_secret", "active", false),
    edge("active", "reattach", "active", false),
    edge("active", "end", "active", false),
    edge("active", "end", "ended", true),
    edge("active", "revoke", "ended", true),
    edge("detached", "register", "detached", false),
    edge("detached", "reattach", "active", false),
    edge("detached", "reattach", "detached", false),
    edge("detached", "end", "detached", false),
    edge("detached", "revoke", "ended", true),
    edge("ended", "register", "ended", true),
    edge("ended", "reattach", "ended", true),
    edge("ended", "end", "ended", true),
    edge("ended", "revoke", "ended", true),
];
