# Deliverable 3d · Session registry deletion

Base `42df582208cf39974f1a9d255715512abcf582ae`. One atomic change. The 20 November owner decision was “Yes, delete 3d.” The 24 November Lead correction uses the branch's main base for before/after comparisons. The [step-zero audit](../2026-11-24-registry-deletion-step-zero.md) records callers, owner authority and retained paths.

Commit `0755a17e3e6b34a32898b1816aae894db2720c07` is the verified head of [draft PR #429](https://github.com/agentswitchboard/agent-collaboration/pull/429). State on hand-back is draft, with hosted checks pending.

## Change

Removed the `lifecycle-observation` crate, Host journal preparation and shutdown, the native background watcher/retry and stored-list write-through, the three MCP tools, their CLI handlers and SDK/wire types, and their dedicated tests. The `journal` and `addresses` CLI groups went through the existing exit-2 retirement. The Host no longer constructs the journal path. The provider store's actual migrated schema is identical to the base. Native status/active-flag types moved within `collaboration-protocol` to the native session catalogue, with the same exported types and wire labels. Scheduling and ownership outside the journal stay in their existing modules.

The preexisting debug journey keeps its prompt, native event and stored-list sections. Its historical queries are replaced by direct endpoint publication, a loaded list and inspect. The provider-only verification driver compares the actual MCP endpoint inventory and sequence at both ends of the idle window. The observable fixture is still its own private root.

The single commit deletes 63 files and edits 75, with 693 insertions and 9,369 deletions. It adds zero tracked files. Generated architecture bookkeeping contributes 43 insertions, including 42 empty rows for packages already on main. The [exact path list](files.tsv) and [per-file counts](numstat.tsv) include production, verification, test and metadata files. Full command output and red receipts are beside them.

## Proof and sensitivity

| Obligation | Clean evidence | Named wrong build and observed result |
| --- | --- | --- |
| V1 present paths | Signed Host child runs its real collaboration startup, publishes readiness, answers an endpoint request and stops. macOS denies the exact file and sidecar paths under a child-only profile. Linux CI uses inotify OPEN/changes from the existing rustix dependency, since macOS sandbox-exec is unavailable there. Main file and sidecars are compared byte-for-byte and by timestamp, or by directory metadata for the directory fixture. All three macOS tests passed. | `std::fs::File::open` added back at the old startup position, discarding the result. On macOS all three fixtures failed at the child-status assertion, each SIGKILL. `v1-v5-wrong-build.log`. The Linux observer was not run locally. |
| V1 absent path | A standalone test asserts no main file or sidecar after a clean start/stop. The signed Host integration child also completed one test and exited 0 under LLDB. The exact-name breakpoints resolved and never stopped it. The observer is a verifier procedure because the shared suite includes Linux and LLDB needs host permission. See command below. | Original main creates the registry and fails the visible result test. The read-only wrong build stops at libsystem_kernel `open` before ENOENT, with the exact absent fixture path and flags `0x1000000`. LLDB's own exit is 0 for both cases, so a breakpoint stop is the red oracle. `v1-main-red.log`, `v1-absent-lldb-wrong.log`, `v1-absent-lldb-final.log`. |
| V2 schema and files | Actual base and clean Host fixtures used the same input settings and injected clock. Post-stop provider `sqlite_master` and all five migration versions/checksums compare exactly. The file inventory differs only by the retired registry. `v2-baseline-*` and `v2-final-*`. | Base inventory exhibits the unwanted file. A disposable copy of the clean fixture with a journal-replacement table added fails schema comparison, diff exit 1 in `v2-schema-negative.log`. This is schema-oracle sensitivity on bytes, not a second Rust build. |
| V3 MCP retirement | Catalogue and real MCP check 24 tools, no journal names, ordinary unknown-tool error and preserved output schemas. The 24 remaining success schema entries are kept from the base snapshot. | Base retains the names and 27 tools. Absence, live unknown tool, and count tests failed at assertions. `v3-v4-red.log`. |
| V4 CLI retirement | Existing compiled process matrix covers the three leaves in JSON and plain form, group help, a quoted argument and top-level help. The fixtures pass a private empty service directory. | Base serves the names instead of returning the retired response. All four matrix tests failed at assertions. `v3-v4-red.log`. |
| V5 no idle Codex watcher | Real Host and Unix listener, manual clock advanced past 30 seconds. From backend publication through withdrawal the only native connection is the caller's loaded-list request, with no background connection. | Put back a native backend connection at the end of `backend_ready`. The same Host test sees 2 connections instead of 1. `v5-idle-connection-red.log`. |
| V6 readiness and withdrawal | The fixture reads published availability/schema, completes loaded inventory against the same backend generation, and checks withdrawal. Existing publication tests cover replacing the generation. | Make the Host's withdrawal a no-op. Public availability stays available and the test fails at the expected unavailable assertion. `v6-v8-wrong-build.log`. |
| V7 retained paths | Touched package suites cover stored order, cursor, scope, source and response limits, native inspect/delivery, provider observation and picker fixtures. The mixed Host fixture now exercises live native loaded listing. The independent real-Codex journey on Luna belongs to the Verifier. | Wrong readiness/idle builds fail the mixed Host journey. Stored catalogue and other retained checks use their original assertions with the journal-only fixture legs removed. Their specific sensitivity runs, where exercised in this commission, are listed in the command record below. |
| V8 start/stop and diagnostics | The three present-path child runs capture warnings, ensure the actual Host start/stop completion marker and compare fixture state. The absent clean debugger run reaches the same completion marker with no journal warning. Clocks are injected and no extra time is advanced for shutdown. | Restore the old journal warning without the store. All three child tests fail the retired-warning assertion. `v6-v8-wrong-build.log`. The no-added-delay scope is a fixture result, without a wall-clock timing claim. |

## V1 absent-path procedure for the Verifier

Run on macOS arm64. Build `cargo nextest run --locked -p codex-router-host --test integration --no-run` in the nominated tree. Select that build's integration executable from Cargo output, sign through `scripts/cargo_debug_signing_runner.sh --sign-only`, verify its signature and record its SHA-256. Use a fresh canonical private short-path fixture directory. This drives the same Host collaboration start, ready/list, and shutdown as the permanent Host tests. It launches no standalone Router or live provider.

```sh
/usr/bin/lldb --batch \
  -o 'settings set target.disable-aslr false' \
  -o "settings set target.env-vars ROUTER_REGISTRY_PROOF_ROOT=$fixture_root" \
  -o 'breakpoint set --shlib libsystem_kernel.dylib --name open --name open$NOCANCEL --name __open --name __open_nocancel -c "(bool)((char*)$x0 != 0 && (char*)strstr((const char*)$x0, \"session-registry.sqlite\") != 0)"' \
  -o 'breakpoint set --shlib libsystem_kernel.dylib --name openat --name openat$NOCANCEL -c "(bool)((char*)$x1 != 0 && (char*)strstr((const char*)$x1, \"session-registry.sqlite\") != 0)"' \
  -o 'process launch' \
  -- "$signed_host_integration_test" --exact journal_failure_isolation::registry_host_child --nocapture
```

Both breakpoint sets must resolve. The correct child must print `registry Host start and stop completed`, report exactly one passed test and exit 0, with no breakpoint stop. Compare the three names in the fixture root after exit. For the wrong build add this exact line before identity construction in `crates/codex-router-host/src/collaboration_runtime/startup_composition.rs`:

```rust
let _ = std::fs::File::open(inputs.directory.join("session-registry.sqlite"));
```

A matching breakpoint must stop the wrong child. Read path and flags at the stop with `memory read --format s --count 1 $x0` and `register read x1` for `open`. The current wrong build hits the wrapper before the absent lookup fails. A sandbox profile alone misses that ENOENT attempt, which is why the debugger procedure is required for the absent path.

## Local runs

All Rust commands use `CARGO_TARGET_DIR="$PWD/target"`, `CC=/opt/homebrew/opt/llvm@22/bin/clang` and matching `CXX=.../clang++`. Executed macOS tests used Cargo's repo signing runner. Nextest focused runs used `--test-threads 4 --no-fail-fast`. Test suites and their counterfactuals are separate tool executions.

| Command or evidence | Count and exit |
| --- | --- |
| `cargo check --locked -p codex-router-host -p codex-router-debug-hosts -p agent-collaboration -p collaboration-mcp --all-targets` | exit 0. |
| Base V3/V4 `cargo nextest run --locked -p agent-collaboration -p collaboration-mcp -E '<retirement group/catalogue cases>'` | 0 passed, 7 failed, 303 skipped, exit 100. |
| Base V1 `cargo nextest run --locked -p codex-router-host --test integration -E 'test(absent_registry_stays_absent) \| test(host_leaves_a_)'` | 1 passed, 3 failed, 250 skipped, exit 100. |
| Combined V1 read-only and V5 first counterfactual run | 0 passed, 4 failed, 249 skipped, exit 100. The three V1 reds count. V5 initially failed at the fixture's expected peer-reset handling, so that V5 red does not count until the corrected run. |
| V5 rerun with the socket close handled and idle connection restored | 0 passed, 1 failed at exact connection count, 252 skipped, exit 100. |
| V6/V8 counterfactual selected Host fixtures | 0 passed, 4 failed at intended assertions, 249 skipped, exit 100. |
| Final focused five Host tests for V1/V5/V6/V8 | 5 passed, 0 failed, 248 skipped, exit 0. |
| `cargo clippy --locked -p codex-router-host -p codex-router-debug-hosts -p agent-collaboration -p collaboration-mcp -p collaboration-protocol -p collaboration-client -p collaboration-runtime -p collaboration-service -p router-clock --all-targets -- -D warnings` | exit 0. |
| `cargo fmt --all -- --check` | exit 0. |
| `pnpm --dir verification check`, `lint`, `format:check`, `test` | exit 0 each. Test 1,459 passed, 0 failed. A deliberate removal of the native readiness rejection failed its proof assertion, 0 passed, 1 failed, exit 1. |
| Base and deleted-build Host snapshot comparison | Signed fixture runs 1 passed each. Provider schema and filtered file diff exit 0. The schema negative exits 1. |
| First wide Rust run | 1,640 passed, 4 failed, 16 skipped, exit 100. One CLI test still expected permission diagnostics from retired operations, one MCP test still expected 27 tools, and two fixture e2e cases lacked their signed debug Host binary. The narrow rerun with both fixes and the documented e2e setup passed 5/5, exit 0. |

No installed Router, home registry database, provider, or Luna journey was run.

## Completed local gates

| Gate | Result |
| --- | --- |
| Final nextest over the nine touched Rust packages, with the fixture Host selected | 1,644 passed, 0 failed, 16 skipped, exit 0. `rust-final.log`. |
| Selected V7 stored catalogue wrong build, increased page budget and inverted source filter | 0 passed, 2 failed, 125 skipped, exit 100. The over-budget page was refused and the interactive results disappeared, which decisively failed the expected success/contents. `v7-catalogue-red.log`. |
| V7 rerun after restoring the two existing guards | 2 passed, 0 failed, 125 skipped, exit 0. `v7-catalogue-green.log`. |
| `cargo deny --locked check bans` | Bans OK, exit 0. `cargo-deny.log`. |
| First module-cycle scan, unblessed | 100 packages and 105 targets, 0 passed, 1 failed, exit 100. Only residue was the reduced collaboration-protocol cycle compared with its old baseline. `ratchet-before.log`. |
| `ARCHITECTURE_BLESS=1 cargo nextest run --locked -p workspace-architecture-check --run-ignored only --success-output final` | 1 passed, 0 failed, 122 skipped, exit 0. The protocol cycle reduces from six modules and 22 edges to five modules and 17 edges. `ratchet-bless.log`. |
| `cargo nextest run --locked -p workspace-architecture-check --run-ignored only --success-output final` | Final unblessed run at the committed source, 100 packages and 105 targets, 1 passed, 0 failed, 122 skipped, exit 0. `ratchet-final.log`. |

## Remaining observation

The signed fixture uses the real Host collaboration composition with an isolated runtime root. The separate Luna journey through the complete managed native runtime still belongs to the Verifier. The Linux access observer awaits the Linux CI run. V7 retained behavior is covered by the named test paths above. Separate captures of every retained MCP input schema and CLI picker screen, and an independent before/after full-Host startup timing comparison, remain unverified.

## Review follow-up

`REGISTRY-DELETION-2: af7a929e1`. The draft PR head is `af7a929e1f7b38d64d7f84a1831deac4aed22e8e`. The follow-up edits two integration test files and two current guides.

- [Data retention](../../docs/architecture/data-retention.md#sqlite-file-modes) records that the Router never opens the old registry or its sidecars and leaves them untouched. The live opener, retention rows and registry vacuum path were removed at lines 8–14, 35–38 and 47–53.
- [Agent collaboration](../../docs/agent-guidance/agent-collaboration.md#cli-discovery) points discovery at the current session inventory and records the exit-2 command retirement at lines 118–123.
- The served SDK endpoint test compares both full descriptions. The wrong build in `SessionOperations::endpoints_list` returned only the first endpoint. The assertion failed with 1 versus 2.
- The no-schema Host fixture explicitly expects no manifest digest. The wrong build published an all-zero digest when no schema was supplied. The assertion failed with `Some(SchemaDigest(...))` versus `None`.

The two-test wrong-build run exited 100 with 2 failures at the named assertions. The clean rerun passed all 8 selected tests, with 279 skipped and exit 0. Focused Clippy with `-D warnings`, formatting and `git diff --check` passed. Evidence is in `review-red.log`, `review-green-final.log`, `review-clippy-final.log` and `review-fmt.log`. Both deliberate production faults were reverted before the commit.
