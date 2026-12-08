# Controller move, next piece · The supervisor keys its failure table by its own type; ACP's error leaves the controller's product code

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 20:41 EST. Deliverable: harness-contract DEL-06. A change of structure only: **no text, kind, stage, effect or code a caller can receive changes.**

## Why, and what was read

The session's controller already answers in neutral types. At every product place I read, the supervisor wraps such an answer into a variant of ACP's `ExternalProviderRuntimeError` only to look it up in a table keyed by that error. Evidence: `../../../evidence/2026-11-26-controller-move/failure-paths/failure-paths.md` (208 uses as paths; 19 of the 41 variants can arrive in a product build, 22 only from the test fixture). Read by me at main `f12b3f853`: all of `external_provider_supervisor/provider_operation_failure.rs` and `provider_create_result.rs`; `provider_owner_prompt.rs:367-398` and `:482-498`; `provider_owner_operations.rs:118-127`; `provider_settings_control.rs:255-275` and `:395-490`; `provider_session_command_port.rs:728-770`; `provider_acp_session_loading.rs:270-430`; `acp-client-runtime/src/provider_acp_error_mapping.rs:1-108`; the error's definition.

**The 19 that can arrive, and from where:**

| From | Variants today | What it really is |
| --- | --- | --- |
| A neutral coded failure (`ProviderWireFailure`) | the nine coded ones: authentication required, session not found, resource not found, unsupported method, invalid parameters, request cancelled, rejected, restore failed, restore refused | The harness said no, with a code and a reference |
| A neutral create failure | `TransportFailure`, `Operation(text)`, `InvalidSetting`, `CreatedWithoutSettings` | Lost; the harness could not; two settings outcomes of a create |
| The supervisor itself | `CompactionUnconfirmed`, `PromptOutputLimitExceeded`, `FrameLimitExceeded`, `SettingOutcomeUnknown` | Built from a completed prompt's local cause, a flag on the seam, a setting's unknown effect |
| The seam's `prepare_prompt` | `Behavior(ProviderError)`, `UnsupportedContent` | The prompt was refused before it was sent |

## The change

**1 · A type of the supervisor's own**, in a new file `external_provider_supervisor/operation_failure_cause.rs`, named for its job: the key of the table that turns a failure into what a caller is told.

```rust
pub(crate) enum OperationFailureCause {
    /// The harness refused or failed with a code and a reference.
    HarnessCoded(ProviderWireFailure),
    /// No answer can be trusted: the connection or the reply was lost.
    ResponseUnavailable,
    /// The prompt was refused before it was sent.
    PromptRefused(PromptRefusal),
    CompactionUnconfirmed,
    PromptOutputLimitExceeded,
    MessageTooLarge,
    InvalidSetting { /* the five fields the variant has today */ },
    CreatedWithoutSettings { /* the five fields the variant has today */ },
}
```

**2 · The seam says why a prompt was refused in a neutral type.** `HarnessConnection::prepare_prompt` returns `Result<PreparedPrompt, PromptRefusal>`. `PromptRefusal` is declared beside the trait: `Selection { kind, message }` with the four kinds `ProviderError` has today and its exact `Display` text as the message; `UnsupportedContent { content_type }`; `Unclassified` for anything else the ACP runtime returns, which takes the table's last row as today. The ACP runtime's implementation of the trait does the conversion; it is the only place that names ACP's error for this.

**3 · The table is keyed by the cause.** `runtime_failure` and `prompt_runtime_failure` take an `OperationFailureCause`. Every row keeps its kind, stage, effect and text exactly. The coded rows match on `ProviderWireFailureKind`.

**4 · Each product place builds the cause straight from the neutral answer**, with no ACP variant in between: `retained_prompt` (three places and the coded failure), `project_owner_create` and its two helpers, the create settlement in `provider_conversation_backend.rs`, the two `prepare_prompt` callers.

**5 · Restore.** `provider_owner_operations.rs` and `provider_acp_session_loading.rs` both wrap a neutral coded failure as ACP's `RestoreFailure::attempted(coded.into())` to reach `load_error_outcome`. That function's coded arms are re-keyed by `ProviderWireFailure` as one function both callers use, with the same outcomes and the same wording. `restore_operation_failure` takes the coded failure.

**6 · Settings.** The one product call of `setting_error` builds `SettingOutcomeUnknown` to reach one arm. That arm becomes a function of its own taking the setting and the value. Nothing else in product code calls `setting_error`.

**7 · What only the test fixture reaches stays, moved out of product code.** The other 22 arms, `map_runtime_failure` in the command port (its only source, `ProviderSteerContentsError::Runtime`, is not built in a product build) and the remaining arms of `setting_error` and `plain_error` are reached only by the fixture, which returns ACP's errors directly. Keep them, word for word, in a module compiled only for tests and the `test-support` feature, beside the fixture, with one test-only conversion from ACP's error to a cause for the 19 that have one. **No existing test changes what it asserts.** Deleting those arms and their tests is a later decision of mine, not this piece.

## Stop and tell the Lead when

- A product path is found that delivers one of the 22 variants the evidence marks "not reachable found".
- Any caller-visible text, kind, stage, effect or code would differ.
- An existing test can only be kept green by changing its assertion.
- `load_error_outcome` has a product caller or input the evidence does not show.
- The trait change forces a change in the scripted second harness used by the tests that I have not named.

## Proof

1. **A permanent table test**, new: for each of the 19 causes, the public failure it gives, as literal kind, stage, effect, code and exact text copied from today's rows. For the coded ones, with a fixed code and reference. For restore, the wording for each coded kind.
2. **The existing 15 tests listed in the evidence's table 4 pass with their assertions untouched**, and so does the whole Host suite.
3. **No product use is left:** in the controller's and the mixed files, every remaining mention of `ExternalProviderRuntimeError`, ACP's `RestoreFailure` and `RestorePhase` is inside `cfg(test)` or `test-support` code. The Verifier lists each mention with its gate.
4. **Wrong builds the Verifier makes on its own copy,** each of which must turn a named test red: one coded row's text changed; the lost-connection row of a prompt dropped so it falls to the last row; a restore's coded wording swapped between two kinds; `PromptRefused` for unsupported content sent to the last row; a coded opening failure on the create path built as `ResponseUnavailable`, which loses its code.
5. **Checks, with commands, counts and exit codes:** `cargo fmt --check`; clippy with warnings denied and the full test run for `codex-router-host` and `acp-client-runtime`; the workspace architecture checks and the module-cycle check from `AGENTS.md`. No workspace-wide run. Build only in the worktree's own `target`.

## Hand-back

- **Implementer** (`01a21521-1238-7be3-bc6a-a36948bebd0f`): a new branch `feat/supervisor-failure-cause` from `origin/main` in your worktree; commit locally, do not push; no amend. Read `AGENTS.md` and the Rust standards first. Files stay under 600 lines where you add them. One message to the Lead: the commit, files and line counts, the commands and results, every place you departed from this brief and why, and the list of what stayed behind in test-only code.
- **Verifier** (`01a21521-27a9-7253-8a85-7da203efaac3`): first, before a candidate exists, send me anything in this proof a wrong build could pass. Then on the frozen commit, in your own worktree: the checks, the wrong builds, and the list for proof 3, with paths to raw output.
- Not user-facing: no version step. This repository is public: no home path, hostname, session id or person's name in code, comments, tests or commit messages.

## Two notes so nothing here reads as a stop

- **The field types of the two settings causes stay as they are.** Several are still declared in `acp-client-runtime` (`AppliedProviderSetting`, `FailedProviderSetting`, `NotAppliedProviderSetting`, `PermissionModeReport`, `InvalidSettingSessionDisposition`), and so is `prepare_prompt`'s input, `ProviderTurnInput`. Those small types move in a later piece. This piece removes the error, ACP's `RestoreFailure` and `RestorePhase` from the controller's product code, and nothing else.
- **The trait has one product implementation**, the ACP runtime's, at `external_provider_runtime.rs:533` (an ACP file, which is the right side for the conversion). If the tests have another, it takes the same new return type; tell me where it is.

## Ruling during the build · 20:44 EST · one cause for "no answer can be trusted"

The Implementer showed, before freezing the create conversion, that today a lost connection and "the harness reported it could not" on the create path reach the same last row of the table, so nothing a caller receives could tell two causes apart, and the diagnostic text is dropped today. Ruled: **one cause, `ResponseUnavailable`.** The key of a table does not carry a distinction no row reads. The conversion has a comment listing which neutral answers arrive there. No logging is added in this piece; today's one debug line for an activation reason stays as it is. The sketch above and wrong build 5 are amended to match.

Logged for later, not built: a diagnostic text from the harness is dropped on the create path with no log line (`OwnerCreateFailure::Operation` and `OpeningFailure::Unavailable`).

## Proof, added after the Verifier's challenge · 20:45 EST

The Verifier read the brief before any candidate. Three points, all accepted.

1. **The two create causes could not be told apart by any public assertion.** Already ruled above: one cause.
2. **A table of failure tuples misses two results that are not failures of that shape.** A create that ends "created without settings" is reported as a success settlement carrying the fields and an owned session, not as an operation failure (`provider_conversation_backend.rs:320-351`). A setting whose outcome is unknown returns the separate settings failure, with no stage (`provider_settings_control.rs:441-452`). So the permanent test asserts **each cause through the function the product code actually calls, in the shape that function really returns**: operation failures as kind, stage, effect, code and text; the create settlement for "created without settings" and for an invalid setting at each of its two dispositions; the settings failure for an unknown outcome.
3. **A table keyed by the cause stays green if the product code builds the wrong cause.** So each conversion is asserted directly as well: for every neutral answer the product code can receive (each `OwnerCreateFailure` and `OpeningFailure` variant, a failed prompt's coded failure, each local cause of a completed prompt, the oversized-message flag, a coded restore failure, each refusal `prepare_prompt` can return), the cause it becomes.

The restore wording and the asserted-row inventory the Verifier is finishing are added to the proof when it sends them.

## Proof, second addition from the Verifier's full challenge · 20:47 EST

Its inventory of the 19 causes against today's tests is kept at `../../../evidence/2026-11-26-controller-move/failure-paths/verifier-pre-build-proof.md`. All accepted.

1. **Today no Host test pins the exact public result for:** compaction unconfirmed, the prompt output limit, the message size limit, create's last-row fallback, restore-failed (both its base and its attempted wording), resource-not-found's attempted-restore wording, restore-refused's stage and effect, the stage of the unsupported-method, invalid-parameters and cancelled rows on delivery, the four prompt-refusal kinds (only some are asserted), and the settings failure beyond its kind and setting. **The permanent test of this piece pins every one of them**, exact, copied from today's code before anything is changed. That is most of its value: these rows have had no witness.
2. **Unsupported content is asserted through the real conversion and both product callers** (the prompt path and the delivery path), not by handing a ready-made cause to the table.
3. **The wrong build for restore wording swaps two rows that differ**, for example unsupported method and invalid parameters. Authentication required, restore refused and rejected share their wording and would not show a swap.
4. **The special wording for a prompt whose connection was lost** ("provider connection lost before the agent ended the turn (providerRetired)") is reached today only by the fixture: the three product callers pass a coded failure, the output-limit cause or the size-limit cause. Ruled: **no product path is invented for it.** It stays with the fixture's test-only code, its existing tests stay green, and the product code has no prompt-specific table function. Logged for me to look at later, outside this piece: what a caller is actually told when a connection is lost mid-turn.
5. **Proof 3 resolves names by their import**, because the machines crate and ACP each have a `RestoreFailure` and a `RestorePhase`.
6. **A green all-targets build does not prove the plain library is free of the test-only code**, because the Host depends on itself with `test-support` for its tests. Add to the checks: `cargo check -p codex-router-host --lib` with no extra features, and say what it shows.

## The Lead's acceptance · 21:30 EST · pull request 459

**Claim accepted:** the supervisor's public failure table is keyed by `OperationFailureCause`; the seam's `prepare_prompt` returns a neutral `PromptRefusal`; the controller's and mixed product code no longer names ACP's error, its `RestoreFailure` or its `RestorePhase`; nothing a caller can receive changed. Branch `feat/supervisor-failure-cause`, candidate `84662594260e9ac4f7e42ea4075c966d26082c7a` on `f12b3f853`, brought up to date with main by a merge (`0b04a13f7`, no conflicts; main had gained only the session payloads change). 29 files, 1,844 lines added, 582 removed.

**What I read myself, at the candidate:** the cause type and the seam's change in full; the whole new table (`runtime_failure`, `coded_runtime_failure`, `restore_operation_failure`) against the old function arm by arm: nine coded rows, the four selection kinds, compaction, the output limit, the size limit, unsupported content and the last row, each with the same kind, stage, effect and text; the ACP side's conversion; the re-keyed load outcome and its wording function; the prompt settlement before and after, for the order of its arms; the create projection; the settings path; the command port; the exports and the gate on the fixture's module. A script of mine took every single-line caller text from the old table (34) and found each in the new product file or the fixture's test-only file; none is lost, and the split is as designed. I checked that the reference text is formatted the same way (`hyphenated`) as the type it replaced.

**What I did not read line by line:** the 403-line fixture module (the old arms moved, by the Implementer's account and the 15 unchanged tests) and the three new test files (about 890 lines). The Verifier's five wrong builds each turned one named test in them red.

**Independent observation (Verifier `01a21521-27a9-7253-8a85-7da203efaac3`, its own worktree, the frozen commit):** 1,162 tests passed (863 Host, 299 ACP), 4 ignored; format; plain library check; clippy with warnings denied; architecture 123 passed; module cycles 1 passed; five wrong builds each red at the intended test, source restored each time. Its report and the occurrence list for proof 3 are kept beside the evidence.

**Ruling on proof 3's one open point:** the five ungated mentions left are in `external_provider_runtime.rs`: the new conversion (three) and the existing re-export and start-up return (two). That file is the ACP runtime's own; the class table of the measurement says ACP for it. So the controller's and mixed files have none. Accepted.

**Departure accepted:** `provider_create_result.rs` moved under the supervisor's folder because, at the top level, it added a module cycle that the ratchet caught. One rough edge I noticed and leave: the fixture's failure module is declared from the supervisor with a path into the runtime's folder.

**Stored data, public interfaces, versions:** none touched. Not user-facing, no version step.

**Risk of merging today:** a caller-visible text or tuple changed by mistake. Against it: my arm-by-arm read, the text script, the new table test, the Verifier's wrong builds, the unchanged 15 tests, and the whole Host suite. The worst case is a wrong failure message on one path, found and fixed in one file.

**Unverified, said plainly:** nothing was run against a real agent for this piece; it is structure only and the suite's scripted agents cover the paths. The new tests' literals were copied from the old source, not produced by running the old code.

## Merged · 21:55 EST

Pull request 459 merged to main as `30b86473548bf9a01ab744a0e1a089439467cf0d` at 21:55 Eastern (squash). Hosted checks at `0b04a13f7`: all passed, none failed, two skipped by design; merge state clean; no comments, reviews or threads. `gh pr view` confirms MERGED and the merge commit; `origin/main` is that commit; version still 0.1.166; no tag, no release.

**What the controller move has left after this piece**, from tonight's measurement: the task loop's home (183 uses in eleven of the session's files); the small types still declared in `acp-client-runtime` (`ProviderTurnInput`, the settings report types, `AutoRealization`, `ProviderSessionActivity`, `ExternalProviderApprovalRefusalReason`, about 58 uses); the split of the 17 mixed product files; then the move itself.
