# S4a Wakes (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `wakes/DEL-02`: Central S4a wake storage, firing engine, machine-link session dispatch (`WakeCommandRpc` / `WaitWakeFirstFireRpc`), Mac Router durable wake handover (`WakeHandoff` / `WakeHandoverRunner` / `ManagedAcpWakeAdapter`), the 12 `/mcp/coordination` wake tools, and `agent-collaboration wake ...`.

## Scope

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. Central wake domain, SQLite/D1 schema (`0020`, `0021`), engine firing, retries, receipt settlement, and `SessionSecret`-authenticated machine-link dispatch on **both** Tokio and local `workerd` (`collaboration-central-cloudflare`, default + `link` variants).
  2. Mac Router durable wake handover (`switchboard-machine-core-store`, `switchboard-message-custody`, `codex-router-host` `ManagedAcpWakeAdapter`), `WakeCoordinator` + 16-wait cap, `WakeOperations`, 12 `/mcp/coordination` MCP tools & golden success schemas, `CollaborationClient`, and `agent-collaboration wake ...` CLI.
  3. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_wake_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
  4. Shipping Host startup uses the Session registrar for Wake tools and generation-guarded provider handover. The signed cases use isolated enrolled Tokio Central, a real WebSocket, an issued binding reopened from SQLite, a fixture Keychain adapter, and a scripted ACP peer.
- **D99 keep-warm (v0.1.194, #543)** sits alongside `wakes/DEL-02`: compiled defaults, per-model overrides and the per-session toggle. Its routes are the Tokio and `workerd` `d99_keep_warm_rpc` / `d99_keep_warm_amendment_scenarios` conformance cases, `verification/targets/workerd-keep-warm.test.ts`, the `fleet-wakes` keep-warm model/toggle store tests, `agent-collaboration` `served_keep_warm_commands`, `codex-router-host` `shipping_keep_warm_startup_test`, and the joined `codex-router-host::integration joined_keep_warm_stack` (including `armed_session_timer`). The commands below already select `fleet-wakes`, `collaboration-central-tokio` and the `workerd` suite; add `-E 'test(/keep_warm/)'` on `codex-router-host` and `agent-collaboration` for the Mac side.
- Live two-Mac staging Wake and keep-warm execution requires its own staging authorization and evidence.

## Commands (Run from Repository Root)

Always run Cargo / Node / `worker-build` commands with `env -u CC -u CXX`. Never run `prepare-sqlx.ts` concurrently with Cargo.

### 1. Central S4a Wakes (Tokio + Workerd Conformance)

```sh
env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
env -u CC -u CXX cargo nextest run -p fleet-wakes -p collaboration-central-core -p collaboration-central-tokio -p central-link-call-composition
```

Rebuild both unoptimized `collaboration-central-cloudflare` test-support Workerd bundles (matching `.github/workflows/ci.yml`), run the TypeScript and Rust Workerd suites, and confirm no orphaned `workerd` process remains:

```sh
env -u CC -u CXX CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support
env -u CC -u CXX CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --no-default-features --features link,test-support
env -u CC -u CXX pnpm --dir verification run test:workerd
env -u CC -u CXX cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration -E 'test(/s4a_wake/)'
pgrep -x workerd || true
```

### 2. Mac Router Handover, `/mcp/coordination`, CLI, and Joined End-to-End Stack

Install the scripted ACP peer's pinned dependencies with `pnpm --dir verification install --frozen-lockfile` before running the signed Host case.

```sh
env -u CC -u CXX cargo nextest run \
  -p switchboard-machine-core-store \
  -p switchboard-message-custody \
  -p switchboard-message-system \
  -p collaboration-service \
  -p collaboration-mcp \
  -p collaboration-client \
  -p agent-collaboration \
  -p workspace-architecture-check \
  -E 'not binary(e2e)'

env -u CC -u CXX cargo nextest run -p codex-router-host -E 'test(/joined_wake_stack|wake_delivery|notice_delivery|message_startup/)'
env -u CC -u CXX cargo nextest run --locked -p codex-router-host --lib -E 'test(/persisted_wake_startup/) | test(shipping_host_refuses_wake_for_unknown_legacy_provisional_and_ended_callers)'
```

### 3. Static & Architecture Gates

```sh
env -u CC -u CXX cargo clippy --workspace --all-targets -- -D warnings
env -u CC -u CXX cargo clippy --locked --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings
env -u CC -u CXX cargo clippy --locked -p collaboration-central-core -p fleet-runtime-ports -p fleet-contracts -p fleet-runtime -p fleet-storage-schema -p fleet-workspace-access -p fleet-engine --target wasm32-unknown-unknown --lib -- -D warnings
env -u CC -u CXX cargo nextest run -p workspace-architecture-check --run-ignored only
cargo fmt --all -- --check
node verification/tooling/check-rust-file-size.ts
```

## Deciding Evidence

- **Shipping Host proof:** The served `wake_send` and `wake_wait_first_fire` use the reopened binding. The test matches the exact ACP prompt, generation guard and recorded Mac `Seen` receipt to Central's accepted first-fire delivery. The refusal case exercises the local proof boundary before Central command dispatch. The guarded retry case holds the real key read, observes the inbox return to `Waiting` and requires the same occurrence to reach the ACP peer and settle after custody recovers. Direct registrar cases cover startup withholding, exact row and carrier rechecks, stale enrollment and organization, and sanitized key and store failures.

- **Central parity:** `s4a_wake_rpc_scenarios` pass identically on Tokio and local `workerd` (including skipping alarm publication on `SessionProofNotAccepted`/`AuthorityLapsed` and keeping `wake_list` pages below `LINK_MAX_EGRESS_TEXT_BYTES`).
- **Mac durability & handover:** `wake_handover::*` proves durable `Writing` claims before `WakeDeliveryPort::deliver_wake`, restoring `Waiting` when a slow inbox commit consumes the mark budget before invoking the port, `WakeHandoverUncertain` and restart recovery settling `Writing -> NotKnown` without duplicate offers, `Delivered` before `Seen`/`Refused`, fair-share receipt frames that prevent direct-mail starvation, and `ManagedAcpWakeAdapter` rendering S4a R9 `⏰ Router wake @<machine>` notices and never returning `Accepted` for queued busy turns.
- **Joined end-to-end proof:** `joined_wake_stack::*` proves `wake_send` -> Central alarm fire -> real link push -> Mac handover -> `Seen` receipt -> Central `Accepted` + concurrent `wake_wait_first_fire` `Fired`, `CannotSteer` single retry + `UnknownSession` immediate `NotDelivered`, and `UnregisteredSessionProofProvider` refusal without forging a secret.
- **Surface & schema contract:** `/mcp/coordination` serves all 12 `wake_*` tools alongside message and schedule tools, zero wake tools appear on `/mcp/session` or `/mcp/workspace`, `coordination_success_schemas.json` matches the full advertised tool catalog, and `agent-collaboration wake` commands succeed over the served coordination socket.
