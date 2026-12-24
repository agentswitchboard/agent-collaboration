# Harness accounts v2

Verify Switchboard account selection, isolation and custody across Codex, Claude, Antigravity, Grok and Cursor. `--harness-accounts-v2` turns the feature on for one Host start; `providers.harnessAccountsV2: true` in Router settings turns it on for later starts. It is off by default.

| Tier | Status | What it can show |
| --- | --- | --- |
| 1–3: machines, stores, custody, adapters, Host composition | Permanent suites | Switchboard behavior with controlled vendors, clocks and leases |
| Installed CLI probe, signed out | Manual; run per declared CLI version | The real CLI honors an isolated home and prints what the parser expects |
| 4: compiled Host started with `--harness-accounts-v2` | **Draft / open** | No journey drives it yet |
| 5: signed-in accounts, live exhaustion, live vault leases | **Draft / open** | Needs separate authorization and real accounts |

A pass in one tier earns no credit in another. Report open tiers as unverified.

Expected outcomes come from the commissioned `DEL-HA-2` design: checks V6 and V7, assumptions A2 and A4, and the Lead decisions for its credit, floor, reset, snapshot and lease rules. Get them from the assignment. Never take the expected result from current output.

Verify the build exactly as delivered. Evidence is a direct positive case beside a negative control, a real boundary, an independent readback, or an unchanged fingerprint. Never edit product code to test a check.

## Prepare the temporary root

Several suites create Unix sockets and check directory modes. Give them a short, private, canonical directory **owned by your own primary group**:

```sh
short_root="$(mktemp -d /private/tmp/ha2.XXXXXX)"
chgrp "$(id -gn)" "$short_root"
chmod 700 "$short_root"
export TMPDIR="$short_root"
```

- **Length.** macOS limits a Unix socket path to 103 bytes, and Grok also needs room for a `.daemon` suffix. A long root fails with `SocketPathTooLong`, and other Grok cases then fail downstream.
- **Group.** A directory made under `/private/tmp` inherits group `wheel`. If you aren't in that group, macOS drops the setgid bit, so the `02700` refusal case never gets its fixture. The primary group is normally `staff`.
- **Canonical path.** Don't shorten a path with a `/.vol/...` alias. Fixtures canonicalize their root, and the alias doesn't resolve.

These are setup failures, not product verdicts. Correct the root and rerun; never relax a test or a path guard. Remove only the directory you created.

## Run the permanent suites

Run from the repository root. Use `cargo` where `cargo gc` is not installed. The configured runner signs test binaries; never launch an unsigned one directly. Host cases that start recording agents need `pnpm --dir verification install --frozen-lockfile` first.

Machines, contracts, controller, store, custody and all five adapters:

```sh
env -u CC -u CXX -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --no-tests=fail --no-fail-fast --success-output final \
  -p switchboard-account-contracts -p switchboard-account-machines -p switchboard-account-store \
  -p switchboard-account-controller -p switchboard-credential-custody -p codex-account-adapter \
  -p claude-account-adapter -p antigravity-account-adapter -p grok-account-adapter -p cursor-account-adapter
```

Host composition, including FM1–FM3, V6 and V7:

```sh
env -u CC -u CXX -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --no-tests=fail --no-fail-fast \
  -p codex-router-host --test integration -E 'test(/^harness_accounts::/)'
env -u CC -u CXX -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --no-tests=fail --no-fail-fast --success-output final \
  -p codex-router-host --lib \
  -E 'test(provider_conversation_create) | test(session_account_pin_store::cost_tests) | test(harness_accounts_v2_defaults_are_absent_and_opt_in_is_explicit)'
```

CLI account commands and flag parsing. The feature keeps spawned binaries away from the production Keychain, and the integration target will not compile without it:

```sh
env -u CC -u CXX -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --no-tests=fail --no-fail-fast \
  -p codex-router-cli --features keychain-test-support --lib --test integration -E 'test(harness_account) | test(harness_accounts_v2)'
```

Metadata and architecture:

```sh
env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
node verification/tooling/check-rust-file-size.ts
env -u CC -u CXX cargo gc nextest run --locked --no-tests=fail -p workspace-architecture-check
env -u CC -u CXX cargo gc nextest run --locked --no-tests=fail -p workspace-architecture-check --test integration --run-ignored only -E 'test(module_cycles_do_not_grow)'
```

The cycle check needs cargo-modules `0.28.0`. Never bless growth.

## Read the evidence

### State machines

`switchboard-account-machines` declares six `state-machine-core` machines: `AccountHealthAndSelectionMachine`, `ExhaustionEpisodeMachine`, `OnboardingCeremonyMachine`, `ProfileRuntimeLifecycleMachine`, `VaultLeaseLifecycleMachine` and `WorkspaceExtensionProjectionMachine`.

- The transition checker compares state **tags** and skips refusals. Exact refusals, unchanged state after a refusal, and preserved episode ID and open time need their direct assertions.
- Closing an episode can start from two states. Require rollback to the exact one it left.
- Retain each Hegel campaign's settings, case count and `ReachTracker` counts. Account campaigns run at least 300 cases. Zero for a required mark fails the claim.
- The vault-lease campaign proves its reducer. No adapter drives that machine, so it is not adapter evidence.

### Store and `SQLITE-COST-01`

Follow [SQLite query cost](sqlite-query-cost.md) for the receipt. The owning tests are `profile_queries_isolate_unrelated_harness_growth` and `bounded_prune_cost_does_not_grow_with_expired_history` in the account store, and `session_account_pin_store::cost_tests` in the Host.

- `list_profiles` uses an index search and then `USE TEMP B-TREE FOR ORDER BY`. That sort covers one harness's profiles. Explain it; checking only for `SCAN` misses it.
- The plan tests hold hand-copied SQL. Compare it with the production statements in `profiles.rs` and `session_account_pin_store.rs`, or a stale copy can stay green.
- SQL accepts any `credit_usage_policy` text. Require Rust to refuse unknown, differently cased and padded values, and the default to read back as `disallow`.
- The targeted policy write refuses an older timestamp. A **full** profile save with a newer timestamp still replaces the policy.

### Custody

- `DataKeyCreation::MustExist` must refuse a missing store without creating anything, and leave a damaged one byte-for-byte unchanged.
- With an injected root key, a wrong key is detected on **read**, not on open.
- After key validation, the sweep removes only `.<canonical UUIDv7>.tmp` files that are regular, single-link, owned by this user and mode `0600`. Links, directories, special files and foreign names must survive, and the store must still open.
- The sweep covers the sealed-file store only. The macOS Keychain store and the profile principal bindings do not use it.
- Tests use a temporary keychain and compile out production Keychain access. They show nothing about the owner's login Keychain.

### Past failures FM1–FM3

All three live in `harness_accounts::legacy_failure_modes`.

| Case | Require | Limit |
| --- | --- | --- |
| **FM1**, exhaustion during a turn | The session keeps its pin. The event names the blocking reset and available headroom. A new session moves to a sibling on the **same** harness, and no other harness is probed or chosen. With paid credits and `Disallow`, an exhausted pinned session is refused with `CreditsBlockedByPolicy` and keeps its pin and load. A weekly floor must not change that, whether the active week is at or below the floor or there is no active week. `Allow`, no or zero credits, and a breached floor with included quota left still admit the pinned session | Fixture turn, not a live provider turn. The case with no active week is covered only in `switchboard-account-controller` and `switchboard-account-machines` tests |
| **FM2**, depleted default login | A real child process sees only the managed home. The unreadable synthetic default `auth.json` keeps its revision | Stand-in Codex child with synthetic canaries |
| **FM3**, hidden credits | Raw Codex JSON, in full and sparse forms, reaches selection. Exact, hidden and unlimited credits give `CreditsBlockedByPolicy`; zero credits do not. `Allow` opens the credit reserve, and a weekly floor closes it again | Schema fixtures, not a captured live payload |

The notice sent to agents must never contain the command that enables paid credits. Only the human refusal may.

### V6 and V7 conformance

`harness_accounts::five_harness_conformance` has two layers. Report them separately.

1. **Real adapters** (`v6_v7_codex`, `v6_v7_claude`, `v6_v7_antigravity`, `v6_v7_grok`, `v6_v7_cursor`): ownership, default-home refusal, exact child environment, redaction, crash fencing and pinned restore. V7 adds gateway, cloud-token and direct-key leases, protected variable names, and expiry one millisecond before, at and after the deadline, both at launch and at confirmation. An unbound vault must refuse.
2. **Controller policy** (`v6_controller_policy_restores_pins_across_all_harnesses`): real store and pins with a synthetic probe registry. Only the Codex case starts from vendor JSON. Credit results for the other four use simulated health and say nothing about their telemetry.

Leases come from a controlled test port. Production stays on the held vault, which refuses every commercial launch.

### Claude create catalogue

`provider_conversation_create` reads the **recorded** settings catalogue after settlement. A lookup against a live session reads its owner instead, so it cannot show that anything was recorded.

### CLI commands

`compiled_harness_account_floor_persists_and_refuses_out_of_range_without_writing` runs the compiled `codex-router harness-account` command against a private root. The library cases cover `credit-policy` and `floor` on all five harnesses, and a policy change seen by an already-open controller. Cursor must refuse a positive floor because it reports no weekly window.

## Protect the default homes

Use this for every step that starts an installed CLI or a compiled Host. It supports A2 (Claude) and A4 (Grok and Cursor), and applies equally to Codex and Antigravity.

Never write to, sign in to, copy from or point a test at `$HOME/.codex`, `$HOME/.claude`, `$HOME/.gemini`, `$HOME/.cursor` or `$HOME/.grok`.

1. Choose the exact files before the run, such as each home's login and settings files. Don't fingerprint a whole directory; caches and session logs change constantly.
2. Record whether each exists, with its size, modification time, inode, link count and mode. Metadata needs no file contents. Hash a credential file only when the assignment grants that read, and never print or keep its contents.
3. Run the journey with every home variable pointing into the private root.
4. Record the same fields again. Require identical values, including files that were absent.

Other signed-in CLIs on the machine can refresh a login during the run. A changed file is then **inconclusive**: repeat with those CLIs idle. Don't blame the journey or excuse the change without evidence.

Unchanged files do not prove Keychain isolation. A2's question about Claude's default macOS Keychain item needs two signed-in isolated profiles and stays open.

## Probe an installed CLI, signed out

This checks a real vendor binary against the adapter's parser without an account. Record the resolved executable, its version and the exit status. Clear the environment, use an empty private home, close standard input, bound the wait and fingerprint the default homes around it. Do not log in, open a browser or send provider input.

```sh
probe_root="$(mktemp -d "$short_root/probe.XXXXXX")"
mkdir -m 700 "$probe_root/agy" "$probe_root/claude-home" "$probe_root/claude-config"
agy_executable="$(readlink -f "$(command -v agy)")"
claude_executable="$(readlink -f "$(command -v claude)")"

env -i HOME="$probe_root/agy" PATH=/usr/bin:/bin AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 \
  "$agy_executable" login --status </dev/null

env -i HOME="$probe_root/claude-home" CLAUDE_CONFIG_DIR="$probe_root/claude-config" PATH=/usr/bin:/bin \
  "$claude_executable" auth status --json </dev/null
```

- **Antigravity.** `agy` 1.6.3 exits 1 with nothing on standard output and exactly `Error: not signed in; run 'agy login' to sign in` on standard error. Another version needs its own reading; compare it with the lines accepted in `auth_status_test.rs`. Any extra line must fail closed.
- **Claude.** Require `loggedIn: false` and a `configDirectory` equal to the isolated directory. A signed-out reading doesn't settle A2.
- **Codex.** Use [Codex account smoke](codex-account-smoke.md), which has its own permissions.
- **Grok and Cursor: draft.** The adapters run `grok usage --json --leader-socket <private socket>` and Cursor's `status --format json`. Before driving either, qualify that Grok's leader process stays in the private root and can be cleaned up by its recorded ID, and that Cursor's status read needs no Keychain access. A4 stays open until both run with unchanged default homes.

A signed-out probe shows home isolation and parsing. It shows nothing about quota, turns, failover or credits.

## Open journeys

Don't present any of these as proven, and don't substitute a fixture.

| Open item | What it needs |
| --- | --- |
| Compiled Host with `--harness-accounts-v2` | A signed debug Host on a private root, an enrolled owner, a driver for each harness, and restart readback of the pin and profile store. Also start once without the flag and require no account storage |
| Signed-in turns on any of the five harnesses | Authorized isolated profiles: two per harness for failover, plus one real prompt and a restart. Never reuse a normal home or start a login without permission |
| Live exhausted Codex account with credits | A redacted live payload showing `ordinaryUsageAllowed`, the limit type and the credit fields together. FM3 uses the checked-in schema until then |
| Live credit spending | Owner approval. Prove that `disallow` spends nothing and that `allow` spends only after included quota ends |
| Live commercial leases from `OrgVaultDO` | The vault service and its owner decisions. Until then, require `HeldVaultSeamUnavailable` |
| Claude Keychain separation (A2); Grok and Cursor home isolation (A4) | The probes above, plus two signed-in Claude profiles for A2 |

Remote and Linux hosts are outside this reference. Custody and adapter checks here run on a Mac and assume no hosting platform.

## Return

Return the commit and tracked state, commands with exit codes and counts, setup failures kept apart from product failures, Hegel reach counts, query plans with both work counts, CLI versions, and the before and after fingerprint result. Mark each tier and each V6 layer supported, unsupported or unknown, and list the open journeys that still apply. Keep raw logs, local paths and account identities in the private evidence directory.
