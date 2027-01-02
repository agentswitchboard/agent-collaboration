# Agent collaboration tests

On macOS, `integration/debug_signing/mod.rs` checks debug executable identities before version output and the GitHub Actions exception.

Run the package with nextest:

```sh
cargo nextest run --locked --profile ci -p agent-collaboration --features quota-reset-test-harness
```

- `integration/main.rs` gathers the 62 former CLI, protocol, fixture and opt-in
  live-debug roots. Each root retains its module namespace and ignore policy.
  `caller_session_token_cli` runs the real CLI inside an admitted session's
  Router layout and checks that it presents, omits or refuses the session's
  `mcp-tokens` file. `conversation_create_target_machine_cli` checks that
  `conversation create --target-machine-id` asks the Router for a cross-Mac
  session instead of a local one, accepts the destination's exact `EndpointRef`
  with a creator on this Mac (by default or by `--from`), and refuses a creator
  on the destination's service before any call. The successful compiled run
  through two Macs and Central is the Host's ignored
  `joined_remote_create_stack::interactive_admission_cli_case`.
  `whoami_dm_address` serves the real message application and checks that
  `whoami` prints the enrolled `machineId`, the `serviceId` and the `dmAddress`
  a `message send` then accepts, reports a typed reason (enrollment state,
  unknown session, outdated Router) with exit 0 when the address is
  unavailable, and that a `--to` naming this Router's serviceId or a
  non-address is refused before the outbox.
- `e2e/main.rs` registers `owned_host` for local debug Host setup and
  `owned_host_startup_proofs` for startup, listener validation and shutdown.
  CI prepares the CLI and `board-debug-runtime` artifacts, then sets
  `CODEX_ROUTER_E2E_HOST_BINARY` and `CODEX_ROUTER_E2E_PARENT` before running this
  target serially. These cases remain excluded from the main workspace test job.
- Other directories hold case expansions and reusable fixtures. An aggregate
  declares each shared helper implementation once. Colocated `*_test.rs`
  files retain helper unit cases; test-only namespace modules preserve every
  former root's unit-case identity while sharing the helper implementation.
  The ACP recipient helper cases run the real Node journal fixture and prove
  that a pending prompt read wakes on its write notice, including a write
  already present before the read starts. Their Rust runtime enables I/O
  without a timer driver, so polling with a native timer fails immediately.

A former binary `<root>` and test `<case>` becomes binary `integration` or
`e2e` and test `<root>::<case>`. Library and binary unit tests keep their names.
Nextest launches each case in its own process. Use `cargo test --no-run` for
compilation measurements; do not replace that process isolation with plain
multi-case `cargo test` execution.
