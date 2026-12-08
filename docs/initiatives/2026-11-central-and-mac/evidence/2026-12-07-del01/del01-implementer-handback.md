# DEL-01 Implementer handback: workerd ceiling-refusal counterparts

- **Role:** 🐒 Implementer Sidekick (Claude Opus 5.5, `claude-opus-5-5`), `complete-design`
- **Branch:** `test/del01-workerd-ceiling-refusals` (base `origin/main` `51d1c3ef5`)
- **Commit:** `c762f9add`, local only, not pushed, unsigned (`git -c commit.gpgsign=false commit`, no `--no-verify`)
- **Paired Verifier (per M2 Lead override):** `codex-local` / `01a250e3-8292-7393-bf0d-96361b40cb3f`

## Outcome

Workerd matches both Tokio oracles exactly: same typed refusal, same column, no write, no retained answer. The stop condition (cross-host divergence) did not trigger.

| Test (workerd) | Tokio oracle | Observed workerd refusal |
|---|---|---|
| `workerd_workspace_drain_preset_validates_the_deadline_before_any_write` | `collaboration-central-tokio/tests/integration/workspace_requests/notices/corruption.rs:396-476` | `Err(Corrupt { reason: BadValue { column: "drain_due_at" } })`; `drain_due_at` still NULL; 0 `workspace_request_log` rows for 7543 |
| `workerd_cadence_retime_rejects_the_next_mark_above_the_ceiling` | same file `:478-542` | `Err(Corrupt { reason: BadValue { column: "mail_notification_windows.due_at" } })`; snapshot (cadence, `due_at`, `updated_at`, `runtime_request_log` count for 7604) byte-identical |

## Files changed

- `crates/collaboration-central-cloudflare/tests/integration/workspace_requests/notices/corruption.rs`: both tests plus a helper, `relocate_below_the_ceiling`. The file went from 318 to 464 lines, within the 600-line limit. The tests live next to the existing workerd notice-corruption tests, which is where Tokio keeps its oracles. They reuse the private `joined_observer` and `post` helpers in `notices.rs`. No new module.
- `Cargo.toml`: workspace version 0.1.187 to 0.1.191.
- `Cargo.lock`: only the 107 workspace package version lines changed (`cargo update --workspace --offline`).
- `crates/collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json`: `x-router-version` 0.1.191.

No product code changed, and no existing assertion changed.

## Decisions (two-way doors)

1. **Abandoning the held request.** Tokio calls `accepted.abort()` after `AfterStoreApplied`. The workerd equivalent is the existing `hold` → `until-held` → `crash` pattern (`notices/corruption.rs` `later_drain_statement_failure…` and `corrupt_existing_notice_body…`). The pattern resets the central object so the held request never finishes its post-commit phase. The spawned task is then aborted.
2. **Relocating authority an hour below the ceiling.** The first run failed inside fixture setup: `relocate_authority` got a 503 from sign-in at `MAX-30_000`. The cause: workerd provisioning runs a central request that must publish an alarm, and no five-minute grid mark exists between `MAX-30_000` (or `MAX-5_001`) and `MAX_ALARM_UNIX_MILLIS`. Tokio's fixture calls `provision_organization` directly and never publishes an alarm, so this is a difference in the fixtures, not in the operation under test. The fix follows the established workerd pattern in `mail/engine_publication_failures.rs:47-67`: relocate at `edge - 3_600_000`, then hold the clock at `edge` and `fresh_auth` there.

## Red/green receipts

The red step put a `_red` suffix on each test's own expected column, one test at a time. No product code was touched.

| Step | Command | Result |
|---|---|---|
| Red, test 1 (`"drain_due_at_red"`) | `env -u CC -u CXX cargo nextest run --locked --no-fail-fast -p collaboration-central-cloudflare --features test-support workerd_workspace_drain_preset_validates_the_deadline_before_any_write` | exit 100; 1 run, 0 passed, 1 failed; panic at `corruption.rs:383` printing `Err(Corrupt { reason: BadValue { column: "drain_due_at" } })` |
| Red, test 2 (`"mail_notification_windows.due_at_red"`) | `… workerd_cadence_retime_rejects_the_next_mark_above_the_ceiling` | exit 100; 1 run, 0 passed, 1 failed; panic at `corruption.rs:458` printing `Err(Corrupt { reason: BadValue { column: "mail_notification_windows.due_at" } })` |
| Green, both restored | `… workerd_workspace_drain_preset_validates_the_deadline_before_any_write workerd_cadence_retime_rejects_the_next_mark_above_the_ceiling` | exit 0; 2 run, 2 passed, 750 skipped |
| Restore confirmed | `git diff --exit-code` after commit | exit 0; the committed file has no `_red` text |

An earlier red/green pair, run before the partitioned suite, showed the same red messages for both tests at once and the same green.

## Gates

| Gate | Command | Result |
|---|---|---|
| workerd bundle | `env -u CC -u CXX worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support` | success |
| workerd link bundle | `env -u CC -u CXX worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --features link,test-support` | success |
| Full Cloudflare suite | `env -u CC -u CXX cargo nextest run --locked --no-fail-fast -p collaboration-central-cloudflare --features test-support --partition count:N/8` for N = 1..8 | each exit 0. Partitions passed 94, 94, 94, 94, 94, 93, 93, 93 = **752 run, 752 passed, 0 failed** (3 reported slow, none timed out) |
| Schema snapshot | `env -u CC -u CXX cargo nextest run -p collaboration-mcp provider_observation_schema_test` | exit 0; 5 run, 5 passed, 220 skipped |
| Format | `env -u CC -u CXX cargo fmt --all -- --check` | exit 0 |
| Clippy | `env -u CC -u CXX cargo clippy --locked -p collaboration-central-cloudflare --all-targets --features test-support -- -D warnings` | exit 0, no warnings |

The full suite ran as 8 nextest partitions because a single foreground run exceeds the 600 s tool limit. The partitions together cover all 752 tests exactly once.

## Not run / unverified

- `node review/src/review-checks.ts --base 51d1c3ef5 --head HEAD`: not run. The latest instruction narrowed the gate list to the commands above, after a `permissionRejected` trip.
- `cargo nextest run -p workspace-architecture-check --run-ignored only`: not run. Only test files and version strings changed; no module structure in any product crate moved.
- In the cadence test, the relocation request at `edge - 1h` makes the central engine record `corrupt_row` attempts for the two overdue notice windows (stderr `central engine: kind=notice_window … class=corrupt_row count=1`). This is engine attempt bookkeeping on firing overdue windows near the ceiling. It does not touch the asserted snapshot: window `due_at` and `updated_at` are unchanged, and there is no 7604 receipt. Tokio's fixture never runs the engine during relocation, so Tokio has no counterpart. Worth a look from the Verifier; I did not investigate it.
