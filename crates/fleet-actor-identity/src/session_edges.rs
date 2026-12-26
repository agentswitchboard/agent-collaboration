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
    edge("missing", "close", "missing", false),
    edge("missing", "reopen", "missing", false),
    edge("active", "close", "closed", false),
    edge("active", "close", "active", false),
    edge("active", "reopen", "active", false),
    edge("closed", "register", "closed", false),
    edge("closed", "close", "closed", false),
    edge("closed", "reopen", "active", false),
    edge("closed", "reopen", "closed", false),
    edge("closed", "reattach", "closed", false),
    edge("closed", "end", "closed", false),
    edge("closed", "end", "ended", true),
    edge("closed", "revoke", "ended", true),
    edge("detached", "reattach", "closed", false),
    edge("detached", "close", "detached", false),
    edge("detached", "reopen", "detached", false),
    edge("ended", "close", "ended", true),
    edge("ended", "reopen", "ended", true),
];
