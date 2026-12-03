# S4a Wakes (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `wakes/DEL-02`: Central S4a wake storage, firing engine, machine-link session dispatch (`WakeCommandRpc` / `WaitWakeFirstFireRpc`), Mac Router durable wake handover (`WakeHandoff` / `WakeHandoverRunner` / `ManagedAcpWakeAdapter`), the 12 `/mcp/coordination` wake tools, and `agent-collaboration wake ...`.

## Scope and Named Production Stand-in

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. Central wake domain, SQLite/D1 schema (`0020`, `0021`), engine firing, retries, receipt settlement, and `SessionSecret`-authenticated machine-link dispatch on **both** Tokio and local `workerd` (`central-worker` + `central-link-worker`).
  2. Mac Router durable wake handover (`switchboard-machine-core-store`, `switchboard-message-custody`, `codex-router-host` `ManagedAcpWakeAdapter`), `WakeCoordinator` + 16-wait cap, `WakeOperations`, 12 `/mcp/coordination` MCP tools & golden success schemas, `CollaborationClient`, and `agent-collaboration wake ...` CLI.
  3. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_wake_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
- **Explicit unverified / stand-in boundary:**
  - Production `codex-router-host` startup (`crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) currently wires `UnregisteredSessionProofProvider` as a named stand-in until `sessions/DEL-16` persists `(central_session_id, central_secret_sealed)` on `provider_session_records`. Until that seam closes, live production Host wake calls refuse with `NoCentralLink` and never forge a session secret; live deployed staging (`a02`/`a03`) wake execution remains separate and requires staging authorization.

## Commands (Run from Repository Root)

Always run Cargo / Node commands with `env -u CC -u CXX`. Never run `prepare-sqlx.ts` concurrently with Cargo.

### 1. Central S4a Wakes (Tokio + Workerd Conformance)

```sh
env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
env -u CC -u CXX cargo nextest run -p fleet-wakes -p collaboration-central-core -p collaboration-central-tokio -p central-link-call-composition
```

Rebuild both unoptimized Workerd bundles, run Workerd conformance, and confirm no orphaned `workerd` process remains:

```sh
env -u CC -u CXX worker-build --dev --no-opt crates/central-worker
env -u CC -u CXX worker-build --dev --no-opt crates/central-link-worker
env -u CC -u CXX pnpm --dir crates/central-worker test
env -u CC -u CXX pnpm --dir crates/central-link-worker test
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
env -u CC -u CXX cargo clippy --target wasm32-unknown-unknown -p central-worker -p central-link-worker -- -D warnings
env -u CC -u CXX cargo nextest run -p workspace-architecture-check --run-ignored only
cargo fmt --all -- --check
node verification/tooling/check-rust-file-size.ts
```

## Deciding Evidence

- **Central parity:** `s4a_wake_rpc_scenarios` pass identically on Tokio and local `workerd` (including skipping alarm publication on `SessionProofNotAccepted`/`AuthorityLapsed` and keeping `wake_list` pages below `LINK_MAX_EGRESS_TEXT_BYTES`).
- **Mac durability & handover:** `wake_handover::*` proves durable `Writing` claims before `WakeDeliveryPort::deliver_wake`, `WakeHandoverUncertain` and restart recovery settling `Writing -> NotKnown` without duplicate offers, `Delivered` before `Seen`/`Refused`, and `ManagedAcpWakeAdapter` never returning `Accepted` for queued busy turns.
- **Joined end-to-end proof:** `joined_wake_stack::*` proves `wake_send` -> Central alarm fire -> real link push -> Mac handover -> `Seen` receipt -> Central `Accepted` + concurrent `wake_wait_first_fire` `Fired`, `CannotSteer` single retry + `UnknownSession` immediate `NotDelivered`, and `UnregisteredSessionProofProvider` refusal without forging a secret.
- **Surface & schema contract:** `/mcp/coordination` serves exactly 16 tools (12 `wake_*` + 3 `message_*` + `notice_cadence_set`), zero wake tools appear on `/mcp/session` or `/mcp/workspace`, `coordination_success_schemas.json` matches all 79 advertised tools, and `agent-collaboration wake` commands succeed while `schedule` stays retired.
