# Controller move, next piece · Seven small types leave ACP's crate for the crates they belong to

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:32 EST. Deliverable: harness-contract DEL-06. A move with re-exports. No behaviour, text or wire shape changes.

## Why, and what was read

After pull request 459 the controller's and mixed product files still name seven types declared in `acp-client-runtime` (59 uses). None of them is ACP's own idea: each is a part of the contract between the controller and a harness, or sits beside session types it names. Evidence, made at `origin/main` `30b864735` from a fresh index: `../../../evidence/2026-11-26-controller-move/body-measure/small-types-and-task-loop.md`. I read its summary, its table of what each candidate crate may depend on with the rule's code quoted, and the definitions of `ExternalProviderCreatedSession`, `ProviderTurnInput` and `FailedProviderSetting`; the other four I take from its tables.

## The homes

| Type | Today | New home | Why there |
| --- | --- | --- | --- |
| `ExternalProviderCreatedSession` | `acp-client-runtime/src/provider_client_contract.rs` | `switchboard-harness-contracts` | What a harness reports after a create. Its fields are already that crate's types |
| `ProviderSessionActivity` | the same file | `switchboard-harness-contracts` | A plain three-way answer about a session |
| `InvalidSettingSessionDisposition` | `provider_session_settings.rs` | `switchboard-harness-contracts` | Part of a settings outcome; plain |
| `AutoRealization` | `permission_mode_plan.rs` | `switchboard-harness-contracts` | Beside `AUTO_PERMISSION_MODE`, which is already there |
| `ProviderTurnInput` | `provider_behavior.rs` | `session-event-model`, beside `ProviderSubmission` | It carries that type; the contracts crate may not depend on the session event model |
| `ExternalProviderApprovalRefusalReason` | `provider_client_contract.rs` | `session-event-model`, beside `ManagedInteractionRefusal` | The same reason |
| `FailedProviderSetting` (an alias) | `provider_session_settings.rs` | `session-event-model`, beside `ProviderSettingFailureReason` | It is the contracts crate's generic type filled in with that reason |

**Names stay as they are.** Two of them say "ExternalProvider" and would be better named for what they are; the rename is its own later step with its own ledger, not this piece.

## The change

1. Each definition moves as written: the same derives, the same doc comments, the same methods (for example `ExternalProviderApprovalRefusalReason::code`). A method whose body names something of ACP's crates or the ACP library does not move with the type; **stop and tell me** if there is one.
2. `acp-client-runtime` re-exports each from its current public path, so no line inside ACP's crates and no test anywhere has to change its path.
3. Every product use in the controller's and mixed files (the 59 in the evidence's table 1) imports the type from its new home.
4. No dependency is added to any crate. The evidence says each new home can already name what the type needs. **Stop and tell me** if the build or the architecture check says otherwise.

## Stop and tell the Lead when

- A type has a method, a trait implementation or a `From` that names ACP's crates or the ACP library.
- A move would add a dependency, or the architecture check or the module-cycle check fails.
- A test has to change more than an import path, or any assertion changes.
- Something of the wire or of a tracked schema or snapshot changes.

## Proof

1. The whole `codex-router-host`, `acp-client-runtime`, `acp-provider-adapters`, `session-event-model`, `switchboard-harness-contracts` and `provider-session-machines` suites pass with no assertion changed; schema and snapshot tests pass with no file regenerated.
2. **No product use is left:** in the controller's and mixed files, no product line names any of the seven through `acp_client_runtime`. The Verifier lists every remaining mention with its gate, resolving names by import.
3. **The moved definitions are the old ones:** for each of the seven, the Verifier compares the definition, its derives, its doc comment and its methods before and after, token for token apart from path qualifiers, and says so per type.
4. Format; clippy with warnings denied for the six crates; `cargo check -p codex-router-host --lib` with no extra features; the workspace architecture tests and the module-cycle check; a `wasm32-unknown-unknown` check of `switchboard-harness-contracts` and `session-event-model` if they are built for wasm today (say whether they are).
5. **One wrong build for the Verifier:** remove one of the re-exports from `acp-client-runtime`; some ACP test or product file must fail to compile, which shows the re-exports are what keeps ACP's paths working and not a leftover.

## Hand-back

- **Implementer** (`01a21521-1238-7be3-bc6a-a36948bebd0f`): a new branch `feat/harness-small-types-to-neutral-homes` from `origin/main`; commit locally, do not push, no amend. One message to the Lead: the commit, the files and line counts, the commands and their results, every departure from this brief, and anything you stopped on.
- **Verifier** (`01a21521-27a9-7253-8a85-7da203efaac3`): first, before a candidate exists, send me anything in this proof a wrong build could pass. Then on the frozen commit in your own worktree: the checks, proofs 2 and 3, and the wrong build.
- Not user-facing: no version step. This repository is public: no home path, hostname, session id or person's name in code, comments, tests or commit messages.

## Ruling on the Verifier's pre-build question · 22:37 EST

**The question.** Change 3 says every Host product use imports the type from its new home; change 4 says no dependency is added. Both cannot hold for the four types that go to `switchboard-harness-contracts`: the Host does not depend on that crate directly. It reaches that crate's types today through `provider-session-machines`, which re-exports them.

**My miss.** I checked that each new home can name what the type needs. I did not check that each user can name the new home. Read now at `origin/main` `30b864735`: the Host's dependency table has `session-event-model` and no `switchboard-harness-contracts`; the contracts crate has no workspace dependency (the policy constant `HARNESS_CONTRACTS` is an empty list) and I found no policy rule limiting who may depend on it; three crates the Host already depends on bring it into the Host's graph.

**Ruling: one edge is added, and only that one.** `codex-router-host` takes `switchboard-harness-contracts` as a normal dependency, `workspace = true`. The four types are imported by their direct path in that crate. No re-export through another crate is invented for them.

Why the direct edge and not a carrier:

- These files are the ones that leave the Host for the controller's own crate. They take their imports with them, and that crate must depend on the contracts crate in any case. A direct path today is the line it will have then.
- A re-export through `provider-session-machines` would say these four are that crate's vocabulary. They are not: none is a part of the session machines.
- It costs one line in a dependency table and one in the lockfile, to a crate with no workspace dependencies. It is undone by deleting the line.

Change 4 now reads: no dependency is added except that one. Proof 2 accepts direct paths into the two new homes and no path through `acp_client_runtime`. The stop conditions are otherwise unchanged: any other new edge, or a failing architecture or module-cycle check, is still a stop.

**Corrected at 22:39 EST: the layer policy does forbid that edge today, and it gains one entry.** I wrote above that I found no rule limiting who may depend on the contracts crate. That was wrong; I had searched the check's `src` and not its tests, where the policy is. The Verifier found it and I have read it: `crates/workspace-architecture-check/tests/integration/crate_layer_policy.rs` lists `codex-router-host` with a closed list of the governed crates it may depend on, the contracts crate is a governed crate and is not on that list, and `crate_layers.rs` `check_policy` refuses exactly such an edge. `acp-client-runtime` and `provider-session-machines` both carry `workspace_boundaries::HARNESS_CONTRACTS.0` on their lists; the Host's list was never given it because the Host has only reached that crate through the machines crate's re-exports.

So the ruling is two lines of input, not one: the dependency, and `workspace_boundaries::HARNESS_CONTRACTS.0` added to the Host's list in `crate_layer_policy.rs`, with a one-line comment that the controller, which still lives in the Host, names the contract it is the consumer of. No assertion in the architecture tests changes. I decide this as the Lead of the harness-contract project: the contracts crate has no workspace dependency, so the edge cannot make a cycle or turn a layer upside down, and the crate was made to be named by the controller. It is shown to the owner in the work log as a choice I made. Anything wider in the policy (another entry, another crate's list, a changed test) is a stop.

**Reversed at 22:40 EST. This paragraph governs; the two rulings above are withdrawn. No Host edge, no policy edit.** The layer table is the owner's crate structure written as a test, and my own standing rule from 24 November is that a red or forbidding policy entry is never resolved by editing the table. I ruled against it twice in ten minutes because I had not opened that rule before ruling. On 25 November the same situation (the CLI needing types of a crate its list does not hold) was settled by re-exporting the needed types by name from a crate the list does hold, with the policy untouched. The same route applies here:

- `provider-session-machines` re-exports the four by name at its root, in one `pub use switchboard_harness_contracts::{AutoRealization, ExternalProviderCreatedSession, InvalidSettingSessionDisposition, ProviderSessionActivity};`, with a one-line comment that the Host names the harness contract through this crate. That crate is how the Host names every other type of the contracts crate today (`ProviderWireFailure`, `ProviderSettingKind`, `EffectiveProviderSettings`, `PermissionModeReason`), and its own list already holds the contracts crate.
- The Host's controller and mixed product files import the four as `provider_session_machines::…`. The three that go to `session-event-model` are imported from that crate directly; the Host already depends on it.
- Change 4 stands as first written: **no dependency is added to any crate, and no policy file changes.** Either is a stop.
- Proof 2 accepts, for the four, the path through `provider_session_machines` and nothing through `acp_client_runtime`; for the three, the path through `session_event_model`. The Verifier also confirms the four re-exports resolve to the contracts crate's declarations and that `Cargo.toml` files, the lockfile and the architecture tests are untouched.

**What this costs, said plainly.** The four are not the session machines' vocabulary, so the re-export is a route and not a home, and it hides that the controller is a direct consumer of the contract. Whether the controller's crate, when it is created, names the contracts crate directly is part of that crate's own policy entry, which is the owner's to see with that design. Logged for it; not decided here.

**Also check:** the schema audit under `verification/tooling/schema-audit` names `InvalidSettingSessionDisposition`, `AutoRealization` and `FailedProviderSetting` in notes, by the phrase "acp-client-runtime" or `acp_client_runtime`. If its checks compare those notes or file paths with the source, update the entries the move makes false and run that package's `check` and `test`; say in the hand-back what changed there. If they are free-text notes no check reads, correct the crate name in the notes and say so.

## Proof, added after the Verifier's challenge · 22:39 EST

The Verifier's full challenge is at `tmp/2026-11-26-harness-small-types/pre-build-proof.md` in its worktree. Its first point is the ruling above. The other four are taken as written; where they differ from the Proof section, these govern.

1. **Where a name is declared does not show how it was imported.** After the move an index reports the neutral crate as the declaring crate even for a line that still imports through ACP. Proof 2 is therefore read from the import text: grouped and multi-line imports, aliases, `crate::` and `super::` routes, re-exports (the Host's own public re-export of `ProviderSessionActivity`, and the alias in the operation settlement file) and the `cfg` each sits under. The same-spelled types of `collaboration-protocol` are told apart from the moved ones by resolving them, never by stripping a prefix.
2. **The wrong build, made exact.** Keep the moved definition and ACP's internal route to it; remove only ACP's public root re-export of `AutoRealization`. The compile error must name an old-path user in `acp-provider-adapters`. One red does not prove seven re-exports, so the clean build also carries a permanent test in `acp-client-runtime` that each of the seven old paths is the same type as its new home (an assignment that only compiles when they are one type).
3. **Doc comments are compared apart from the Rust tokens,** indentation aside, because a token comparison does not see them.
4. **The two export-byte tests live outside the six suites.** `main_success_schema_keeps_export_bytes` and `published_observation_schema_keeps_export_bytes` in `collaboration-mcp` are run on the candidate with no update variable set, and the tracked schema and snapshot bytes are unchanged from the baseline.
5. **Wasm is chosen by the graph, not by the crate's name.** Neither new home is in the Worker's or the conformance roots today; the Verifier rechecks the graphs on the frozen commit and says what it found. If neither is there, no wasm build is owed for this piece.

## Acceptance by the Lead · 23:16 EST

Accepted at `91764039f5081cd064436873a89be4d3d9276a43` (pull request 460), against this brief as last ruled.

- **Read by me:** all 28 files of `8b6640263` against `30b864735`, then the six files of the follow-up `91764039f`. The seven definitions moved as written; ACP re-exports each from its old path; the four contracts types reach the Host through the `provider-session-machines` root and the three others through `session-event-model`; no manifest, lockfile or policy file changed. I asked for the follow-up myself: three moved definitions had been placed between a neighbouring type and its impl, and three files had two `use` lines for one crate.
- **Verifier** (`01a21521-27a9-7253-8a85-7da203efaac3`), exact head, report at `tmp/2026-11-26-harness-small-types/frozen-verification.md` in its worktree: six suites 1,374 passed and 4 ignored at `8b6640263`; the difference to `91764039f` is exactly three moves and three import groupings, with 226 affected tests passed; architecture 124 passed and 1 skipped; the module-cycle check passed; every manifest, lockfile, policy and tracked schema identical to the base; proof 2 finds no path through `acp_client_runtime` for the seven in the supervisor's product files; proof 3 finds seven matching doc comments and six token-identical definitions, the seventh differing by one optional comma that rustfmt dropped (ruled formatting); removing only ACP's public `AutoRealization` route fails both adapters at `claude_behavior.rs:58` and `cursor_behavior.rs:68`. Neither new home is in any wasm root, so no wasm build was owed.
- **Hosted checks at that head:** 11 passed, 2 skipped (cache pruning and the proof job, which skip on every pull request).
- **Not done, and not this piece:** `AppliedProviderSetting`, `NotAppliedProviderSetting` and `PermissionModeReport` are contracts types the supervisor still imports through ACP's re-exports; the task loop's home; the schema-audit notes' line ranges, which drift by one line here.
- **Risk of merging today:** a type move with re-exports and no behaviour change. The worst case is a compile error in a crate nobody built; the whole workspace is built by the hosted checks.
