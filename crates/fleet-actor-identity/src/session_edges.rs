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

/// Every edge the session machine can take. An end or revoke of an active
/// session of an ended enrollment stores the ending it read; a register of
/// one changes nothing.
pub(crate) const TRANSITIONS: &[Transition] = &[
    edge("missing", "register", "active", false),
    edge("missing", "end", "missing", false),
    edge("missing", "revoke", "missing", false),
    edge("active", "register", "active", false),
    edge("active", "confirm_secret", "active", false),
    edge("active", "end", "ended", true),
    edge("active", "revoke", "ended", true),
    edge("ended", "register", "ended", true),
    edge("ended", "end", "ended", true),
    edge("ended", "revoke", "ended", true),
];
