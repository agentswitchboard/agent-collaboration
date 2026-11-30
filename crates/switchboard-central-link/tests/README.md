# Switchboard Central link tests

Module tests drive the link policy with explicit elapsed time and independent expected state.

The integration target uses real loopback WebSockets and an injected clock. The
C5 cases assert the advertisement order across reconnect, both typed refusals
and ordinary traffic on the original socket, and the existing phase and decode
fault behavior. The `mac_calls` cases cover Central-to-Mac `CallMac` dispatch,
once-per-connection duplicate suppression, wrong-target and unannounced refusals,
slow handlers across heartbeats and renewal, connection-scoped cut cleanup, and
the 64-open / 4,096-seen bounds.
