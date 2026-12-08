# Build piece · the controller's move: the last two places its product code reaches into the Host's own files

Written 10:46 EST, 27 November 2026, by the Mac Lead. Code read by me at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`. No behaviour changes; no text a caller can see changes; no crate, manifest, lockfile or architecture rule changes.

## Why

The controller's files are leaving the Host for a crate of their own (DEL-06). Measured today (`../../../evidence/2026-11-27-controller-move/what-still-holds.md`; my reading of it is the last section of `2026-11-25-the-controller-leaves-the-host.md`), the controller's product code still names two things in files that stay in the Host. Both are plain values and pure functions that sit in the wrong file. This piece moves them, in the Host, so that the later move of files is only folders and paths.

## 1 · Work roots: split the file

`crates/codex-router-host/src/provider_work_roots.rs` (133 lines) holds two different things:

| Goes with the controller's files | Stays where it is |
| --- | --- |
| `ProviderWorkRoots`, `WorkRootsHook`, `AskOutsideHook` and its `command`, `session_work_roots`, and the private `shell_quoted` that `command` uses | `launch_node`, `install_work_roots_hook`, the two constants for the hook's source and file name, and the hook script under `provider_work_roots/` |

Put the left column in a new file beside the controller's set-up code, `crates/codex-router-host/src/provider_session_setup/session_work_roots.rs` if `provider_session_setup.rs` has or can take a folder cleanly, otherwise `crates/codex-router-host/src/session_work_roots.rs`; say which and why. Definitions move as written: same derives, same doc comments, same visibility or narrower. Every importer changes its path. The stay-behind file imports the types it needs from the new one. Its tests move with what they test.

Ten rows of today's measurement name these types (the supervisor's `set_work_roots` and `work_roots_for`, its `create`, `BindingSessionSetup` and its accessors, `restore_setup`, `session_work_roots` in the set-up file, and the door's `open` and `prepare_adopted`). After this piece none of them names a file that stays.

## 2 · The text for a failed restore: move two pure functions

`external_provider_supervisor/provider_operation_failure.rs:155` (`restore_operation_failure`, controller code) calls `crate::provider_acp_session_loading::load_error_reason` (`provider_acp_session_loading.rs:379`), which calls `coded_load_outcome` in the same file. `load_error_reason` takes the contract's `ProviderWireFailure` and returns text.

- Read `coded_load_outcome` and everything it names. **If it and `load_error_reason` name only types of the contracts crate, `collaboration-contracts`, `collaboration-protocol` and the standard library**, move both, as written, into the controller's failure file or a small file beside it, and have `provider_acp_session_loading.rs` call them from there. Every text stays byte for byte.
- **If either names a type declared in an ACP crate or in a file that stays in the Host, stop** and tell me what it names. Do not design a new value for it.
- `closed_restore_reason` takes ACP's `RestorePhase` and is not called by controller code: leave it.

## Not in this piece

The task loop, the command port (it stays in the Host), cache warming (it stays in the Host), `provider_session_scratch.rs` (it moves later with the controller, as it is), test fixtures named inside product files, any new crate.

## Rules

Rust only; load `domain-rust` and the principles `separate-the-concerns` and `write-for-the-reader` first. Branch `refactor/controller-last-product-reach-backs` from `origin/main`. The worktree's ordinary `target`; `CC=/usr/bin/clang CXX=/usr/bin/clang++`; never a new build folder. No existing test's assertions change; a test file may move and its imports may change. Files under 600 lines where natural. Nothing merged; no pull request opened by you. No home path, hostname or account in anything pushed.

## Proof to send

1. `git diff --stat origin/main`, and for each moved definition the old and new location.
2. `cargo nextest run --locked -p codex-router-host` and `-p acp-client-runtime`: counts and exit codes. `cargo fmt --check`; `cargo clippy -p codex-router-host --all-targets -- -D warnings`.
3. Both architecture runs: `cargo nextest run -p workspace-architecture-check` and the same with `--run-ignored only`.
4. A grep showing no file among the controller's and mixed product files (the class list is `../../../evidence/2026-11-26-controller-move/body-measure/file-classes.ts`) names `provider_work_roots::` or `provider_acp_session_loading::` any more.
5. The text check: for each `ProviderSessionLoadOutcome` variant, the string `load_error_reason` returns before and after, from a test that already exists or one you add beside the moved function.
6. The branch and commit.

## Part 2, redesigned · 11:00 EST, after the Implementer's stop and a reading

**What was wrong in part 2 above.** I wrote that `load_error_reason` could move if it named only contract types. It takes a contract type and returns text, but in between it goes through `ProviderSessionLoadOutcome` and `ProviderSessionLoadRejection`, declared in the Host's loading file, which is the result type of the Host's own loading and delivery code. I had read the signature and not the body. Part 2 above is withdrawn.

**What the reading found** (`../../../evidence/2026-11-27-controller-move/restore-failure-text.md`; I read its summary and its four tables, and `provider_acp_session_loading.rs:14-80, 292-345, 379-405` and `provider_operation_failure.rs:150-163` myself): nothing in that file is ACP's by type; ACP classifies its own errors upstream and this file sees only the contract's kind, code and reference. For a coded failure the mapping can produce only two things: a rejection (session not found, or refused by the provider) with its code and reference, or "unavailable" with a text. `RestorePhase` is set and then ignored by the formatter. Nine kinds give seven exact texts, pinned by an existing table test (`operation_failure_cause_test.rs:134`).

**Ruling: share only the coded projection** (the reading's cut A).

- A small pure module beside the controller's failure table, `external_provider_supervisor/restore_failure_text.rs`: one function from `ProviderWireFailure` to a closed value (rejected as session-not-found or as provider-rejected, each with its code and validated reference; or unavailable with its text), and the renderer of that value's text. It names the contracts crate and the reference type the Host's rejection already uses; nothing of ACP, nothing of the Host's loading.
- `restore_operation_failure` calls that module and no longer names `provider_acp_session_loading`.
- The Host's `coded_load_outcome` wraps the same value into its own outcome at the attempted phase, and `ProviderSessionLoadRejection::safe_detail` uses the same renderer, so there is one place where each text is written.
- `ProviderSessionLoadOutcome`, `ProviderSessionLoadRejection`, `load_error_reason`'s other arms, `closed_restore_reason` and everything asynchronous stay in the Host's file. If `load_error_reason` has no caller left, it is removed with its unreachable arms; say so in the hand-back.

**Why not move the whole outcome group (cut B):** the outcome is what the Host's loading returns to delivery (ready, already loaded, not loaded, live elsewhere and so on). The controller's failure table uses none of that. Moving it would put the Host's delivery vocabulary in the controller to satisfy one call.

**Proof for part 2:** the existing nine-kind table test passes unedited (it is the byte oracle for the seven texts); the delivery-route and command-port tests that assert these texts pass unedited; a grep shows no controller or mixed product file names `provider_acp_session_loading::`; one wrong build (a changed literal in the new renderer) turns the nine-kind test red, restored from git. Second commit on the same branch, after the work-roots split.
