# S4a Wakes (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `wakes/DEL-02`: Central S4a wake storage, firing engine, machine-link session dispatch (`WakeCommandRpc` / `WaitWakeFirstFireRpc`), Mac Router durable wake handover (`WakeHandoff` / `WakeHandoverRunner` / `ManagedAcpWakeAdapter`), the 12 `/mcp/coordination` wake tools, and `agent-collaboration wake ...`.

## Scope and Named Production Stand-in

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. Central wake domain, SQLite/D1 schema (`0020`, `0021`), engine firing, retries, receipt settlement, and `SessionSecret`-authenticated machine-link dispatch on **both** Tokio and local `workerd` (`collaboration-central-cloudflare`, default + `link` variants).
  2. Mac Router durable wake handover (`switchboard-machine-core-store`, `switchboard-message-custody`, `codex-router-host` `ManagedAcpWakeAdapter`), `WakeCoordinator` + 16-wait cap, `WakeOperations`, 12 `/mcp/coordination` MCP tools & golden success schemas, `CollaborationClient`, and `agent-collaboration wake ...` CLI.
  3. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_wake_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
- **Explicit unverified / stand-in boundary:**
  - Production `codex-router-host` startup (`crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) currently wires `UnregisteredSessionProofProvider` as a named fail-closed stand-in until `sessions/DEL-16` persists `(central_session_id, central_secret_sealed)` on `provider_session_records`. Until that seam closes, live production Host wake calls refuse with `NoCentralLink` and never forge a session secret; live deployed staging (`a02`/`a03`) wake execution remains separate and requires staging authorization.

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

- **Central parity:** `s4a_wake_rpc_scenarios` pass identically on Tokio and local `workerd` (including skipping alarm publication on `SessionProofNotAccepted`/`AuthorityLapsed` and keeping `wake_list` pages below `LINK_MAX_EGRESS_TEXT_BYTES`).
- **Mac durability & handover:** `wake_handover::*` proves durable `Writing` claims before `WakeDeliveryPort::deliver_wake`, restoring `Waiting` when a slow inbox commit consumes the mark budget before invoking the port, `WakeHandoverUncertain` and restart recovery settling `Writing -> NotKnown` without duplicate offers, `Delivered` before `Seen`/`Refused`, fair-share receipt frames that prevent direct-mail starvation, and `ManagedAcpWakeAdapter` rendering S4a R9 `⏰ Router wake @<machine>` notices and never returning `Accepted` for queued busy turns.
- **Joined end-to-end proof:** `joined_wake_stack::*` proves `wake_send` -> Central alarm fire -> real link push -> Mac handover -> `Seen` receipt -> Central `Accepted` + concurrent `wake_wait_first_fire` `Fired`, `CannotSteer` single retry + `UnknownSession` immediate `NotDelivered`, and `UnregisteredSessionProofProvider` refusal without forging a secret.
- **Surface & schema contract:** `/mcp/coordination` serves exactly 16 tools (12 `wake_*` + 3 `message_*` + `notice_cadence_set`), zero wake tools appear on `/mcp/session` or `/mcp/workspace`, `coordination_success_schemas.json` matches all 79 advertised tools, and `agent-collaboration wake` commands succeed while `schedule` stays retired.
