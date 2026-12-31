# Switchboard Central link tests

Module tests drive the link policy with explicit elapsed time and independent expected state.

The integration target uses real loopback WebSockets and an injected clock. The
C5 cases assert the advertisement order across reconnect, both typed refusals
and ordinary traffic on the original socket, and the existing phase and decode
fault behavior. The `mac_calls` cases cover Central-to-Mac `CallMac` dispatch,
duplicate suppression for live and recently settled calls, wrong-target and unannounced refusals,
slow handlers across heartbeats and renewal, connection-scoped cut cleanup, and
the 64-open limit and rolling 4,096-entry history. A single registered socket
serves 5,001 calls in each direction. The `ticket_authority_feed` cases cover the
ticket authority subscription each registered connection makes: Central's
refusal reaches the sink and the connection keeps carrying Central calls, while
a frame for another session or one the sink cannot apply replaces the connection.

The integration target needs the `test-support` feature:
`cargo nextest run -p switchboard-central-link --features test-support`.
