# A debug Router with its own root

On macOS, run `scripts/cargo_debug_signing_runner.sh --sign-only <path>...` after each build, before recording hashes or launching debug executables directly.

Get the caller's declared source, normal signed artifacts, allowed debug root/profile, provider executables and private evidence directory. This recipe adds no permissions. Use the actual host permission mechanism if authorized process/state access is sandbox-blocked; do not switch identities, roots or transports around denial. Keep production and other controllers untouched.

Build verification binaries in the declared worktree's normal `target/debug`, with no per-run or scratch Cargo target override. After all consumers settle, clean only the owned target with the repository's Cargo cleanup policy; a shared tree's other build owner must remain undisturbed. Keep receipts and other evidence outside every `target/`.

Install the pinned dependencies with `pnpm --dir verification install --frozen-lockfile`. Read `RuntimePlan` in `verification/observations/runtime/runtime-plan.ts`. Put its JSON in the run's private evidence directory and set `RUNTIME_PLAN` to that path. The plan names the declared checkout and qualification, private or allocated Router root, loopback port, evidence, Codex profile/config, global Claude CLI, Claude Agent SDK path (`claude_sdk_path`, passed to the Host as `--claude-sdk-path`, qualified at `>= 0.3.341`), Cursor executable and allocation deadline. The proxy opens `provider-proxy.sqlite`. Legacy `--claude-acp-executable` / `--claude-acp-arguments` flags are retired in `DEL-11` (`claude_adapter` and `claude_node` remain only as retired schema fields and cannot launch Claude on the current Host); use `claude_sdk_path` and [Claude Native SDK journeys](claude-sdk-journeys.md).

`profile` and `codex_config` name the saved normal Codex debug profile and `config.toml`; both are read-only and require the caller's read grant. Select a fresh free loopback port, excluding every caller-protected port. `native_cwd` must name an existing directory with an exact preexisting trusted project entry in normal config.toml; preflight reads it and refuses to create or broaden trust. Use that cwd for native bootstrap/recipient creation; provider work stays in the private lifecycle workspace. Resolve installed executables on this machine. `claude_executable` must equal the first qualified global `claude` on the unchanged Host PATH; `driver-binding.json` retains its canonical path and SHA256. `verification/observations/runtime/runtime-qualification.ts` mirrors `global_claude_executable.rs`, including package search directories, transient package targets, SDK exclusions and effective execute access. Mismatch fails before any Router requester. Qualification supplies exact normal binary paths/hashes and empty `testGuardFeatures`; the caller declares source/build equivalence. Never copy old run IDs or machine install paths into a portable plan.

```sh
node verification/observations/runtime/owned-runtime.ts "$RUNTIME_PLAN"
```

Use a persistent execution context with the actual required host grants and a declared signed binary implementing the isolated debug Host's in-memory endpoint-only projection. The helper checks source, strict debug signature/hash, process access, root ownership, database consumers and the selected free port before launching. It retains one Router across Host A/B. Preserve an exact live OS requester if approval is pending; never spawn another. The binary validates the saved profile at its own port and projects only its endpoint to the selected port. The apparatus never writes or restores either Codex configuration file.

`codex-home-before.json` records both files' SHA256, size and modification time before any requester. `configuration-*.json` records read-only comparisons before each Host launch, at readiness and after Host shutdown; cleanup records the final comparison. The saved profile stays strict: every boundary requires its complete fingerprint to match. For config.toml, retain whole-file fingerprints as observations and only TOML table headers, raw-section SHA256, repeated-table occurrence and change classifications; never retain configuration values. Compare each section's enclosing array-element association as well as its text hash: moving a child table between entries counts as a section change. Only changed desktop tables and project tables unrelated to this run are permitted. Any changed section naming a run path or actual run identity, any other changed section, malformed TOML or unreadable state stops dependent work and stays untouched. A preexisting trusted cwd entry may remain identical. The allowed external section classes do not identify their writer. Apparatus write-open controls still forbid writes to either normal file.

Wait for `router-ready.json` and `host-A-ready.json`, then run the independent read-only check:

```sh
node verification/observations/runtime/owned-runtime.ts "$RUNTIME_PLAN" --check
```

It checks recorded PID/UID/birth/group/executable, binary hash, health version and same-root Host publication. Health is readiness, not credential usability; a genuine provider journey proves that separately. `/v1/models` is not a Claude credential oracle. Launch owners: `crates/codex-router-cli/src/host_command/{mod,foreground_launch}.rs`, `crates/codex-native-integration/src/debug_profile_projection.rs`, `crates/codex-router-host/src/lifecycle_owner/startup_convergence.rs` and `claude_provider_launch_environment.rs`.

Adopted outcomes: interaction SQLite `requirements.md`, `specification.md`, `program-design.md` under `docs/specs/2026-10-04-interaction-sqlite`, especially R1/R4/R5/R6/R7; push `docs/specs/2026-09-30-router-push-format/specification.md` R15/R20. For any replacement typed-callback route, require the adopted outcome and actor/target ruling from the commission; the old MCP decision tools are unavailable. The owner's assignment determines permitted test actors.

## Reopen and cleanup

After exact callback/tool/turn and operation settlement, close only the synthetic provider Sessions; verify their terminal/applied/confirmed close operations. Write `reopen.json` in runtime `evidence` to request Host A close and B startup. Host B starts only after that explicit request and within the allocation deadline. Deadline expiry during readiness, waiting or between phases, and any unexpected Host exit (including exit 0), produce a non-null lifecycle failure and cannot authorize B. `stop.json` requests cleanup without a reopen. Require A exit 0/no errors/no remaining owned processes, then B readiness with a new epoch and the same service/root/signed binary. The lifecycle verifies that A's database consumers, sockets and publication are gone before B starts; it keeps the external Router alive.

`verification/observations/callbacks/interaction-readback.ts --help` reads scoped rows and the singleton global revision in one read-only transaction. `--before` accepts only identical answered/decided records, creation instants, database root and revision. Query the same exact IDs publicly through Host B too. Exact cancelled-row equality can prove negative-history persistence, never successful callback consumption.

For exact recorded-inventory cleanup, `verification/observations/runtime/process-inventory.ts --help` provides independently runnable `--capture-root <this-run-host-started.json> --inventory-output <fresh-file>` and `--settle-inventory <recorded-file>` actions with the runtime plan. It checks stable PID/UID/birth/group/executable, excludes mutable parent from identity, acquires descendants only from matching roots, and tolerates an independently disappeared PID. Capture again after all callers settle before planned cleanup. Keep the separately retained Router out of Host A's inventory. No inventory grant permits signalling an unrecorded process.

After B readback, write `stop.json` in runtime `evidence`. Inspect `lifecycle-settlement.json`: require no remaining owned processes/cleanup errors, `configurationGuardPassed: true`, an identical saved-profile fingerprint and surviving evidence. `codexHomeUnchangedExactly` separately reports literal whole-file equality and may be false only when the config section guard admits the observed external section classes. Keep the before/after whole-file fingerprints and label the writer unattributed. No restore is attempted, including after an external edit. Stop only exact recorded report-server processes after fresh identity checks and close only the owned tab. Never kill by process name or remove evidence directories. Retain every failed/uncertain operation ID.

## Apparatus gates and return

```sh
pnpm --dir verification run check
pnpm --dir verification run lint
pnpm --dir verification run format:check
pnpm --dir verification test
```

These are apparatus checks, not product proof. Return machine/build/source/root/client, genuine IDs, actual callbacks/tool/turn, public/SQLite row/revision/creation-time readbacks, owning reopen, screenshot kind, commands/exits and cleanup. Mark every claim supported, unsupported or unknown, naming harness defects and unreachable routes separately. Acceptance remains with the Lead.

Provider controls register actual returned Session/operation/interaction identities in private `guard-identifiers.jsonl`; native correlation registers its exact supplied thread/turn/Push IDs. Keep this ledger in the runtime evidence directory and never copy another run's identities. Table checks reject a changed section naming any registered identity. Register metadata-only native bootstrap identities there before the next boundary too, using `registerGuardIdentifiers(runtimeEvidence, actualReturnedTarget)` from `verification/observations/runtime/readonly-codex-home.ts`.

The observation views use Zod and lossless JSON decoding. Typed views validate only used fields; complete raw snapshots remain authoritative for exact equality, including unknown fields and nanosecond timestamp strings. Controlled lifecycle tests use only recorded harmless local subprocesses and a synthetic pipe fixture; those results never count as native/provider runtime proof.
