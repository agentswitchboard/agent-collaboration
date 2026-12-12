# Antigravity multi-account ACP

Lasting **draft** for `antigravity-local`: create selects an eligible native AGY account; later load, resume and prompt keep its persisted account and original principal. A pinned quota refusal reaches the caller as `providerRejected`, while a new conversation may use another account. This reference indexes permanent tests and a manual native journey. Its complete live route requires qualification on a declared target; it adds no driver or execution authority.

Expected outcomes: the commissioned R6 design, D1–D8, I1–I8 and §8, with the current verification commission's explicit amendments. Obtain those sources from the assignment; never replace the oracle with current output. The native SQLite workaround targets AGY `1.5.29`; other versions require compatibility qualification. The version-bound reader is described in [the upstream workaround](../../../../docs/upstream-workarounds/2026-12-11-agy-acp-429-end-turn.md).

## Declare and qualify the target

Record the commit and tracked state, execution host, normal debug artifacts and SHA256 values, isolated private Router root and collaboration service directory, authorized caller, cwd/access, native AGY version/executable/hash, two authorized profile homes, private evidence directory and allocation deadline. Keep local paths and identities in run evidence. Use normal `target/debug`; preserve evidence outside build output. Do not install builds, redirect normal Codex state or replace production.

Before launch, verify signatures and SHA256 on the execution host, including transferred copies. Router and collaboration CLI require `dev.shravansunder.<executable>.debug`, team `974QD84WVC`; a test Host requires its expected `dev.shravansunder.test.<name>` identity. A version string is not byte identity. Cargo uses `scripts/cargo_debug_signing_runner.sh`; built children launched directly require its `--sign-only` step first.

Use the assignment's isolated Host launch on an enrolled test host, feeding account setup into that same root. Require the current service identity, usable `antigravity-local` catalogue with advertised models/efforts, and authorized caller access. Apply the main skill's read-only runtime check where its launcher applies. A port, stale endpoint or test helper returning without its fixture environment is insufficient. A missing enrolled launcher is a setup gap, not permission to use an unauthenticated fixture Host as native acceptance.

Qualify two distinct signed-in principals with isolated `agy login --status` and `agy usage --json` probes. One must be Gemini-exhausted but eligible for an advertised third-party model; the other must have positive Gemini capacity. AGY retains credential custody. Never read or copy OAuth token contents. New sign-in/reauth needs its own authorization; existing profiles do not authorize changing their principal.

## Permanent gates: Tiers 1–4

Run at the repository root. Serialize Cargo consumers and SQLx preparation. Use `cargo gc` when installed, otherwise `cargo` with the same arguments. Fixture setup uses `pnpm --dir verification install --frozen-lockfile` when authorized. Process tests need an authorized writable temporary root short enough for macOS Unix sockets; permission or `SUN_LEN` failures are setup failures, not product verdicts.

```sh
env -u CC -u CXX -u CODEX_ROUTER_HOST_INHERITED_LOCK -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --profile ci --no-tests=fail --no-fail-fast --success-output immediate -p codex-router-state -p codex-router-selection -p provider-session-machines -p acp-provider-adapters -p acp-client-runtime -p codex-router-antigravity-pool -p switchboard-session-store -p switchboard-session-registration -p switchboard-harness-contracts
```

Tier 1/2 selectors include `antigravity_accounts`, `antigravity_account_selection`, `operation_scope`, `uncertainty_cell_machine`, `antigravity_profile_adapter`, `antigravity_steps`, and `switchboard-session-store::integration provider_registration::antigravity_session_upserts_preserve_the_original_account_pin`. The pool's public-path tests live in Host integration; an empty pool test binary supplies no proof.

Set `AGY_STEP_RECEIPT` to the assignment's absolute private native protobuf fixture file. Its bytes and local path stay outside the skill. Explicitly run the ignored actual-byte decoder case:

```sh
env -u CC -u CXX -u CODEX_ROUTER_HOST_INHERITED_LOCK -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --profile ci -p acp-provider-adapters --lib --run-ignored only --no-tests=fail --success-output immediate -E 'test(native_step_receipt)'
```

Require type-17 structured refusal versus type-15 quoted response, malformed/non-429 controls, historical-index exclusion and fail-closed inspection at their real boundaries. Saved native bytes prove codec compatibility, not a live Router turn.

```sh
env -u CC -u CXX -u CODEX_ROUTER_HOST_INHERITED_LOCK -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --profile ci -p codex-router-host --features test-support,runtime-test-support --test integration --no-tests=fail --no-fail-fast --success-output immediate -E 'test(antigravity_stateful_pbt)'
env -u CC -u CXX -u CODEX_ROUTER_HOST_INHERITED_LOCK -u NO_COLOR SQLX_OFFLINE=true cargo gc nextest run --locked --profile ci -p codex-router-cli --features keychain-test-support --test e2e --no-tests=fail --no-fail-fast --success-output immediate -E 'test(antigravity_multi_account_e2e)'
```

Tier 3: `crates/codex-router-host/tests/integration/antigravity_stateful_pbt.rs` and its concurrent-history, crash-stage, pool-history and launch-case modules retain real SQLite/Tokio/Host boundaries with controlled AGY profiles. Tier 4: `crates/codex-router-cli/tests/e2e/antigravity_multi_account_e2e.rs` and `antigravity_profile_actions.rs` drive compiled account commands and a separate signed test Host with fake AGY. Neither supplies live Google-provider credit.

Retain Hegel settings, printed seeds/reproduction inputs, actual history count and post-assertion `ReachTracker` counts. Zero required reach fails the claim. Check generated transitions against an independent model: same-ID/unequal-quota concurrent creates, both native-ID pause points, true exhaustion-mark expiry, family isolation, stale finishers, restart and required crash stages. Constructing store stages is storage proof, not a running Host crash/no-replay witness. Tier 4 requires at least 15 multi-step process histories with original pin readbacks. A no-op `isolated_provider_host` PASS is not E2E proof. Turmoil is N/A for this local stdio/SQLite feature under R6.

Require affected peer-provider regression suites and the full workspace nextest gate from R6. Focused greens do not clear a broader red. Static and architecture gates include:

```sh
cargo fmt --all -- --check
env -u CC -u CXX SQLX_OFFLINE=true cargo gc clippy --workspace --all-targets -- -D warnings
env -u CC -u CXX SQLX_OFFLINE=true cargo gc check --workspace --all-targets
env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
node verification/tooling/check-rust-file-size.ts
env -u CC -u CXX cargo gc nextest run --locked --profile ci -p workspace-architecture-check --test integration --run-ignored only --no-tests=fail -E 'test(module_cycles_do_not_grow)'
```

The ignored cycle gate needs cargo-modules `0.28.0` and zero baseline growth; never bless growth. Follow `REVIEW.md` for other affected gates and judged-check dispositions; exit 0 does not dismiss findings or uncertainty. Keep behavioral red/restore for pre-dispatch pin commit, managed-launch pin persistence, scoped/idle-create concurrency, environment scrub, duplicate-principal/mismatch refusal and per-turn attribution. Map each mutant to the actual changed guard and failed assertion; file counts or exit 100 alone do not establish distinct guard coverage.

## Manual native journey: Tier 5

Use qualified signed normal debug `codex-router` and `agent-collaboration`. Conversation calls supply the declared `--service-directory`, authorized actor and required cwd/access, with `--json`. Retain exact operation IDs and terminal outcomes. CLI grammar lives in `crates/agent-collaboration/src/conversation_commands.rs`, `conversation_settings_commands.rs` and `conversation_operation_commands.rs`.

1. **T5.1 — Enroll/list.** Run `codex-router account antigravity add --router-root <root> --label <label> --profile-home <home>` for each authorized signed-in profile, then `codex-router account antigravity list --router-root <root> --json`. Privately correlate distinct principal digests and account IDs; display only redacted hints. Verify actual per-profile `agy acp` children: isolated `HOME`, forced file storage, `--gemini-dir .gemini`, `--app-data-dir antigravity-cli` and private log destination. Inspect environment names without secret values.
2. **T5.2a — Cold healthy create/turn.** On a fresh isolated Host/pool, the first normal `conversation create` uses `--endpoint antigravity-local --mode auto --model gemini-4-neon --effort low`. Record cache state/prior probes and distinguish the 10-second **Host admission** budget from total model/create latency. Require admission success, healthy selection and matching `antigravity_account_id` on the operation and session record. Prompt through `conversation prompt --to <SessionRef JSON> --text <fresh harmless marker>`; require the exact nonempty reply, confirmed effective Neon/low settings and terminal/applied/confirmed operation state. A warmed retry cannot close a failed cold gate; Busy/None is an honest refusal, not success.
3. **T5.2b — Second pin/actual 429.** Use a third-party model advertised on the Gemini-exhausted profile, with authorized eligibility/ranking control that selects it. Third-party capacity alone does not guarantee that choice. Verify this session's pin differs from T5.2a. On that same session, use `conversation settings set --target <SessionRef JSON> --actor <Identity JSON> --setting model --value gemini-4-neon`, then `--setting effort --value low`; require both effective confirmations. Prompt the existing session. Require its new native type-17 step with structured 429 `RESOURCE_EXHAUSTED`/`QUOTA_EXHAUSTED` and reset metadata; public `kind=providerRejected`, `providerCode=429`, `stage=settlement`, `effect=none`, account label/reset timestamp; and terminal/none/confirmed operation state. Inspect only error metadata after the pre-turn cursor, never retain raw trajectory. A fresh Gemini create must still select healthy. An exhausted-only create refusal cannot replace this pinned dispatched turn.
4. **T5.3 — Restart both pins.** Save both SessionRefs, account IDs and terminal records. Gracefully SIGTERM only the recorded isolated Host; await exit and owned-child cleanup, then relaunch the same qualified bytes/root with a new process identity. Use `conversation load --target <SessionRef JSON> --cwd <cwd> --access <access>` for each session, then prompt both, checking effective Neon/low settings and unchanged distinct pins. Healthy replies; exhausted returns the typed 429. Preserve historical outcomes. Ranking changes never repin either session; missing load cannot be hidden by creating a replacement session.
5. **T5.4 — Exhausted-only refusal.** In a separately declared isolated root, enroll only the exhausted profile and attempt a new Gemini create. Require pre-dispatch unavailability naming `QuotaExhausted(reset)`, no effect, no allocated session and zero session records. Keep this eligibility observation separate from T5.2b.
6. **T5.5 — Reauth custody.** Permanent CLI case `live_login_child_excludes_second_writer_and_dispatch` exercises a real Router login parent with a fake AGY child: parent-only SIGKILL, surviving child, second writer and pinned dispatch refused, then recovery after child exit with no late writes. Separately authorized native `agy acp` FD proof requires a non-CLOEXEC inherited `auth.lock`, child survival after wrapper SIGKILL, lock refusal while alive and acquisition after exit. Native ACP FD survival does not prove native `agy login`; report those boundaries separately. This recipe grants no additional fault injection.

Use `conversation operation show --operation-id <id> --service-directory <directory> --json` for public readback. Read/reopen exact operation/session metadata in the isolated `provider-operations.sqlite`; retain stage, effect, reconciliation state and account pin. A started event is not terminal proof. Never write pins/auth state or seed session rows to force a live result. Missing principals, selection control, authorized probes or qualified launch remain explicit gaps; required success/exhaustion/restore observations stay open.

## Coverage and return

| R6 obligation | Deciding observation |
| --- | --- |
| D1/D2, I6 | Native credential custody, typed separate registry, duplicate-principal refusal and scrubbed children; no token reads. |
| D3/D7 | One endpoint, policy in its declared non-Host owners, isolated runtimes; zero-profile guidance without default unprofiled launch. |
| D4, I1/I2 | Pin before dispatch/managed registration and catalogue lookup; immutable across upsert/load/resume; both native pins after restart. |
| D5/D6/D8 | Ordered current-turn classification before owner settlement; real 429 versus quote/historical/corrupt-DB controls, correct refusal/unknown effects, surviving queue and auth-only pre-dispatch refusal. |
| I3/I4 | Family/window eligibility, newer-mark precedence and reset expiry; idle-slot priority, unequal-quota concurrency and balanced equal-account load. |
| I5 | All five crash stages, no second native create, honest reconciliation, registered pin loadability and reservation release on failure/cancellation/race paths. |
| I7/I8 | Peer regressions and injected-clock freshness/reset/cooldown campaigns; static inspection is not behavioral reach. |

Return supported/unsupported/unknown for each obligation, with source/build/configuration/client, command/exit/count, exact operation/pin readbacks, seed/reach, signatures/hashes, provider version, privacy and cleanup evidence. Separate own runs, reused receipts and unrun steps. Operational qualification stays open until a separately commissioned observation drives this draft on its real target. Keep run history outside the skill.

Require zero raw email/token hits across retained CLI/Host output and diagnostics; retain counts and redacted errors without printing secret-bearing matches or credential references. Record production process identities read-only before/after; equal counts alone do not prove unchanged processes. Stop only identity-checked run-owned processes, require zero remaining scratch processes and preserve evidence. Leave account profiles and production Router untouched; cleanup never authorizes credential deletion or production replacement.
