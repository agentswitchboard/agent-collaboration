# Switchboard Central link tests

Module tests drive the link policy with explicit elapsed time and independent expected state.

The integration target uses real loopback WebSockets and an injected clock. The
C5 cases assert the advertisement order across reconnect, both typed refusals
and ordinary traffic on the original socket, and the existing phase and decode
fault behavior. The `mac_calls` cases cover Central-to-Mac `CallMac` dispatch,
once-per-connection duplicate suppression, wrong-target and unannounced refusals,
slow handlers across heartbeats and renewal, connection-scoped cut cleanup, and
the 64-open / 4,096-seen bounds. The `ticket_authority_feed` cases cover the
ticket authority subscription each registered connection makes: Central's
refusal reaches the sink and the connection keeps carrying Central calls, while
a frame for another session or one the sink cannot apply replaces the connection.
The `refusing_central` case covers a Central that registers a Mac and then refuses it:
the pause between connections grows, and the log names each new reason once.

The integration target needs the `test-support` feature:
`cargo nextest run -p switchboard-central-link --features test-support`.
