# Predictions before measurements

- INFERRED. Warm local session switch and held scroll should be governed by the unchanged client renderer, with negligible marginal cost on either link when no remote read occurs.
- INFERRED. Live text and interrupt will exceed the 100 ms marginal threshold on the phone link, even with a warm store; permission settlement and prompt delivery may as well. The optimistic prompt row should still appear locally quickly.
- INFERRED. Cold window, missed history and switching to an unheld session should be slowest; pressing Home may cost more than any one page because it needs the complete history coverage before a fold.
- INFERRED. App startup theme negotiation can impose a local one-second delay independent of transport. A known terminal-theme handoff can remove that cost on both arms.
- INFERRED. Remote data arrival and renderer paint should be measured separately. Added feed delays model measured prior experiments but cannot reproduce packet loss, reconnection, scheduling and actual phone behavior.
