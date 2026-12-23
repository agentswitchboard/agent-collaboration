# Verifying a Codex Router change

## Where the rules are read from

Before declaring verification complete, the 🔬 Verifier reads this index and
`.agents/skills/verify-codex-router/**` at the destination commit before the
change, as defined in [REVIEW.md](REVIEW.md#where-the-rules-are-read-from).
Use `git show <merge-base>:<path>` and record the resolved SHA. Evaluate
proposed rule changes separately. Run the checks on the candidate.

## Changed paths and mandatory verification

Apply every matching row. Use the [Journeys table](.agents/skills/verify-codex-router/SKILL.md#journeys)
for the entry point, fixtures and limits of each observation.

| Changed paths | Required evidence |
| --- | --- |
| `crates/*/migrations/**`, `**/*.sql`, `crates/fleet-*/**`, `crates/workspace-rules/**`, `crates/sqlite-storage-maintenance/**`, `crates/central-storage/**`, `crates/sqlx-durable-object*/**`, `crates/collaboration-central-*/**`, `crates/switchboard-*-store/**`, `crates/switchboard-session-log/**`, `crates/codex-router-state/**`, `crates/agent-session-inventory/**`, `crates/codex-native-integration/**`, `crates/ui-preference-store/**`, `**/board_*.rs`, `**/*_store*.rs` | [sqlite-query-cost](.agents/skills/verify-codex-router/references/sqlite-query-cost.md). Supply `EXPLAIN QUERY PLAN` with every scan explained and compare 100 with 5,000 rows. Check O(1) lookups and O(page size) reads per active target. |
| `crates/collaboration-central-*/**`, `crates/sqlx-durable-object*/**` | Exercise [Central on Tokio and workerd](.agents/skills/verify-codex-router/references/central-runtime.md). For alarm or hibernation changes also use [Durable Object hibernation](.agents/skills/verify-codex-router/references/durable-object-hibernation.md). |
| `crates/fleet-wakes/**`, `crates/fleet-schedules/**`, `crates/agent-automation/**` | Follow [S4a wakes](.agents/skills/verify-codex-router/references/s4a-wakes.md) and [S4b schedules](.agents/skills/verify-codex-router/references/s4b-schedules.md) for the affected paths. |
| Session, TUI or provider code | Select the affected session, terminal or provider [journeys](.agents/skills/verify-codex-router/SKILL.md#journeys). |
| Link transport or staging configuration | Select the affected link or staging [journeys](.agents/skills/verify-codex-router/SKILL.md#journeys). Staging requires separate authorization. |

## What the verification receipt must contain

Name the tested commit SHA, target and rule source. Include exact commands,
exit codes, observed outputs, counts and any gap. Preserve open and draft
journeys. A missing route leaves the corresponding behavior unverified.

## CI boundary

The [50,000-row SQLite and workerd benchmark](.github/workflows/nightly-perf-do-cost.yml)
runs nightly or by manual dispatch. Keep it outside pull-request CI. Each
matching change still needs its own query-cost receipt.
