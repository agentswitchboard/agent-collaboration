# Frozen supervisor failure cause verification

Candidate `84662594260e9ac4f7e42ea4075c966d26082c7a`, tree `1bcd1be5d69fc7eb88f2bcc769998083c9662fcd`, parent `f12b3f8531479cef0946c547e2a6dc9b8d0b2a10`. Exact target received from the Implementer at `router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a21ac2-a094-70c2-9d6b-aef11a34d315`. Independently pinned a clean detached verifier checkout and used only its normal `target/`. The adopted proof is the Lead's amended brief at design `2eb477d9242415f3c7dfd59b5eed450d15cffbab` and the pinned pre-change caller outputs. The baseline, exact attempted-restore matrix, and accepted amendments are in `pre-build-proof.md`.

## Green at the pinned tree

| Command | Result | Raw output |
| --- | --- | --- |
| `cargo fmt --check` | Exit 0 | `format-846625942.log` |
| `cargo check --locked -p codex-router-host --lib` | Exit 0 with ordinary library features | `plain-host-846625942.log` |
| `cargo nextest run --locked --profile ci -p codex-router-host -p acp-client-runtime --test-threads 4 --status-level all --final-status-level all --no-fail-fast` | 1,162 passed, 0 failed, 4 skipped, exit 0. 863 Host and 299 ACP passes. All 15 baseline Table 4 cases and all 7 indexed new witnesses passed within that run. | `packages-846625942.log`, `named-green-846625942.log` |
| `cargo clippy --locked -p codex-router-host -p acp-client-runtime --all-targets -- -D warnings` | Exit 0 | `clippy-846625942.log` |
| `cargo nextest run --locked --profile ci -p workspace-architecture-check --test-threads 4 --status-level all --final-status-level all` | 123 passed, 0 failed, 1 skipped, exit 0 | `architecture-846625942.log` |
| `cargo nextest run --locked -p workspace-architecture-check --run-ignored only --test-threads 4` | `module_cycles::module_cycles_do_not_grow` passed (235.434s), 123 skipped, exit 0. `cargo-modules` 0.28.0. | `module-cycles-846625942.log` |

The signed package run used the repository runner, local process/socket access, `CARGO_BUILD_JOBS=4`, and Xcode Clang for `CC` and `CXX` because the inherited Homebrew paths were stale. There was no alternate Cargo target directory. Both package suites had finished in the Implementer's worktree before the verifier's broad test run. I compared the existing assertions with `git diff` from the pinned parent. In the 15 tests the altered lines concern imports/fixture routing and added cases, and the existing assertions are intact. The package log contains four pre-existing ignored runs.

## Proof 3

The occurrence-by-occurrence result is `proof-3-type-gates.md`, with `proof-3-all-source-matches.log` as the pinned search receipt. There are 112 token hits in earlier Controller/Mixed files and 171 supplemental Host source hits. The restore types kept in ordinary controller code resolve to `provider-session-machines`. The fixture's ACP restore types are gated. The error is removed from the supervisor's table and command port. There are five ungated ACP type tokens in `external_provider_runtime.rs`, which the earlier inventory calls Mixed. The brief explicitly assigns the three prompt adapter conversion tokens to that file's ACP side. The other two are unchanged ACP initializer/re-export tokens. I reported the outstanding literal-file-scope distinction to the Lead (`router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a21ac5-6600-7a02-a464-cb1be12656dd`). The plain library compile is independent evidence that the ordinary graph builds without the test-only proof code and does not override this source result.

## Failure controls and remaining checks

The baseline package run was green before deliberate changes. Controls run one at a time in the verifier worktree via `run-controls.mjs`, each with a unique source anchor, the exact named test, no retries, and restoration to the pinned source before the next control. The script requires exactly one named test failure with its intended signature and checks the clean tracked worktree after each. These are deliberate sensitivity reds.

| Temporary control | Exact test (leaf name) | Failure and raw output |
| --- | --- | --- |
| AuthenticationRequired coded explanation changed | `coded_projection_preserves_the_base_tuple_and_attempted_restore_wording` | The tuple matched except for exact text, which rendered `optional` instead of `required`. `red-coded-wording-846625942.log` |
| Fixture-only lost-prompt row removed | `lost_provider_prompt_has_terminal_unknown_effect_and_sanitized_reason` | The fixture reached the generic after-dispatch wording instead of `providerRetired`. `red-legacy-lost-prompt-846625942.log` |
| UnsupportedMethod and InvalidParams attempted-restore text swapped | `coded_projection_preserves_the_base_tuple_and_attempted_restore_wording` | The UnsupportedMethod load outcome carried the InvalidParams text and retained its code/ref. `red-restore-wording-swap-846625942.log` |
| Real ACP unsupported media converted to Unclassified | `unsupported_media_keeps_the_same_failure_through_prompt_and_delivery` | The returned tuple became OutcomeUnknown/Settlement/Unknown with generic text rather than UnsupportedCapability/Validation/None with `unsupportedContent{image}`. `red-unsupported-content-fallback-846625942.log` |
| Coded opening answers mapped to ResponseUnavailable in the create converter | `coded_opening_on_create_keeps_the_provider_code_and_reference` | The first assertion saw ResponseUnavailable instead of HarnessCoded carrying the fixed code and reference. The green case goes on to compare the full public result. `red-coded-create-fallback-846625942.log` |

Each nextest red was exactly 1 selected failure, 0 passes, 608 skipped, exit 100. `controls-846625942.log` is the wrapper summary, exit 0. The five logs start with the candidate pin, the command and the single-file mutation, and end with the expected-red and restoration status. `named-green-846625942.log` carries each corresponding unmodified pass. After the final control all tracked files matched the exact pin and `git diff --check` passed. Clippy and both architecture gates use that restored source.

All verifier processes have exited. The verifier worktree is clean and detached at the declared tree. This handback is local scoped proof. The literal Mixed-file boundary distinction remains with the Lead.

**Checkpoint.** Direct exact-head handback delivered to Mac-lead (`router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a21ad5-d99e-78e2-ae02-bac6c2162b3a`, `peerMessageWritten`).
