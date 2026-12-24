# Debug Host test contracts

The seven bin targets enable their colocated unit tests. Run the existing Host
launcher unit tests with
`cargo nextest run -p codex-router-debug-hosts --features runtime-test-support`.
They cover automation launch options, permissions and diagnostics; board Host
argument parsing; acceptance ownership and proof settings; and imagegen audit
and profile projection. The provider-only launcher has no unit cases. Run the
Route A authenticated launcher's unit and Central+Host restart tests
(`authenticated-provider-debug-host`, covering launch options, file-backed
fixture keychain round-trip, and `authenticated_create_and_child_load_survive_central_and_host_restart`)
with
`cargo nextest run -p codex-router-debug-hosts --features local-central-debug-host`.

The `e2e` aggregate requires `signin-test-support`. Its
`central_signin_launcher` journey starts the compiled
`CARGO_BIN_EXE_central_sign_in_launcher` as a separate owned process. It checks
the exact localhost/socket/link-origin readiness envelope, socket mode 0600, typed stdin
and stderr IPC, unknown-org observation without creating a store, real signed
provisioning and floor rows with no reserved person proof, one clock reaching a renewal and a
new org, refusal of an unknown command and malformed time command followed by
live valid commands, SIGTERM and SIGINT with stdin still open, socket removal,
and an external fresh-root restart. Signed statement and observation comparisons never print
their values on failure. Child failure cleanup uses `kill_on_drop`; successful
shutdown explicitly waits and reaps. Event waits use the existing nextest case
budget, with no wall-clock sleeps or test timeouts.
Machine journeys drive the private approval/token routes. The owner creates their
workspaces over the CLI's direct `/ws/cli` socket on the launcher's loopback TCP
listener, whose origin readiness publishes as `linkOrigin`. They compare both
machines, independent allowance snapshots, creation-ordered approvals and
canonical UTC timestamps/nulls. A separate first observation after idle expiry
checks Automatic audit rows and the generation fence.
`public_routes` checks that the TCP listener admits fresh web and CLI bearers on
`/ws/web` and `/ws/cli` with only `switchboard.v1` echoed, refuses a foreign web
`Origin` with an empty 403, and that `/person-link` answers 404 there; and that the
private Unix socket answers 404 for `/ws/web`, `/ws/cli` and `/person-link`.

Run that aggregate with
`cargo nextest run -p codex-router-debug-hosts --features signin-test-support --test e2e`.
It is a whole-process startup journey; there is no integration aggregate.
These development launchers are never dependencies of production crates. Build
the normal automation Host without features to keep test credential guards out.
