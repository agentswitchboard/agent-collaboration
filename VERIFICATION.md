# Verifying a Codex Router change

## Where the rules are read from

Before declaring verification complete, the 🔬 Verifier reads this index and
`.agents/skills/verify-codex-router/**` at the destination commit before the
change, as defined in [REVIEW.md](REVIEW.md#where-the-rules-are-read-from).
Use `git show <merge-base>:<path>` and record the resolved SHA. Evaluate
proposed rule changes separately. Run the checks on the candidate.

## The preview first

Every change to the Router, the app or the website that a person or an agent uses: run `node verification/preview/preview.ts run` on the exact commit before anything longer and before staging. It starts Central, two Macs, the website and the app and uses real agents ([how to run it](verification/preview/REVIEWER.md)). A needed step that failed or did not run means the change goes back; it is not a gap to report. The preview does not replace staging.

## Which features to check

Find what your change can affect, and run those [feature checks](.agents/skills/verify-codex-router/SKILL.md#features) with real agent programs against a build of your commit. Take every row that fits. A change that no person or agent can notice needs none; say so in the receipt.

| Your change touches | Check |
| --- | --- |
| The Router's tools, how agents find them, admission, or the agent skill and guidance that ship with the Router | [tools](.agents/skills/verify-codex-router/references/feature-tools.md) |
| Starting, prompting, opening again or closing sessions, helpers, an agent program's adapter or settings, or the link between Macs | [sessions](.agents/skills/verify-codex-router/references/feature-sessions.md) and tools |
| Requests for permission, who answers them, or an agent's modes | [approvals](.agents/skills/verify-codex-router/references/feature-approvals.md) |
| Wakes, schedules, clocks or delivery to a session that is doing nothing | [time](.agents/skills/verify-codex-router/references/feature-time.md) |
| Threads, posts, search, workspaces or messages | [board](.agents/skills/verify-codex-router/references/feature-board.md) and tools |
| A migration, or how a stored row is read | [upgrade](.agents/skills/verify-codex-router/references/feature-upgrade.md), after the test on a filled store |

## Changed paths and mandatory verification

These component checks come in addition. Apply every matching row; the other [checks of one component](.agents/skills/verify-codex-router/references/component-checks.md) are there when you need them.

| Changed paths | Required evidence |
| --- | --- |
| `crates/*/migrations/**`, `**/*.sql`, `crates/fleet-*/**`, `crates/workspace-rules/**`, `crates/sqlite-storage-maintenance/**`, `crates/central-storage/**`, `crates/sqlx-durable-object*/**`, `crates/collaboration-central-*/**`, `crates/switchboard-*-store/**`, `crates/switchboard-session-log/**`, `crates/codex-router-state/**`, `crates/agent-session-inventory/**`, `crates/codex-native-integration/**`, `crates/ui-preference-store/**`, `**/board_*.rs`, `**/*_store*.rs` | [sqlite-query-cost](.agents/skills/verify-codex-router/references/sqlite-query-cost.md). Supply `EXPLAIN QUERY PLAN` with every scan explained and compare 100 with 5,000 rows. Check O(1) lookups and O(page size) reads per active target. |
| `crates/collaboration-central-*/**`, `crates/sqlx-durable-object*/**` | Exercise [Central on Tokio and workerd](.agents/skills/verify-codex-router/references/central-runtime.md). For alarm or hibernation changes also use [Durable Object hibernation](.agents/skills/verify-codex-router/references/durable-object-hibernation.md). |
| `crates/fleet-wakes/**`, `crates/fleet-schedules/**`, `crates/agent-automation/**` | Follow [S4a wakes](.agents/skills/verify-codex-router/references/s4a-wakes.md) and [S4b schedules](.agents/skills/verify-codex-router/references/s4b-schedules.md) for the affected paths. |

## What the verification receipt must contain

Name the tested commit SHA, target and rule source. Include exact commands,
exit codes, observed outputs, counts and any gap. Attach the
report of the feature checks. A failed or not-run row stays in the receipt with
its reason. A missing route leaves the behavior unverified.

## CI boundary

The [50,000-row SQLite and workerd benchmark](.github/workflows/nightly-perf-do-cost.yml)
runs nightly or by manual dispatch. Keep it outside pull-request CI. Each
matching change still needs its own query-cost receipt.
