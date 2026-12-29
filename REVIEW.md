# Reviewing a codex-router change

This file tells any reviewer (agent or person) where to read the rules, which areas a diff touches, and which local rules block a merge. It adds repository criteria to [AGENTS.md](AGENTS.md); per-area depth lives in [`.agents/skills/review-codex-router/SKILL.md`](.agents/skills/review-codex-router/SKILL.md).

## What review is here

`codex-router` ships the enrolled Mac Router, Central (Tokio and Cloudflare Workers/DO), local MCP/CLI surfaces, harness adapters, and terminal clients. Review checks that a change fits its adopted design and owner decisions, obeys the local rules below, and carries real proof for what it claims. Running live target journeys belongs to [`verify-codex-router`](.agents/skills/verify-codex-router/SKILL.md); running automated Rust nudges belongs to [`sunstack-review-checks`](.agents/skills/sunstack-review-checks/SKILL.md).

## Where the rules are read from

The rules are read from the destination branch at the commit before the change's own commits, never from the change, and the review names the source it read.

[AGENTS.md](AGENTS.md#reviews-automations-and-skills) adopts this rubric and its loaded files at that policy revision (never through candidate worktree links):

- `AGENTS.md` and `REVIEW.md`;
- `.agents/skills/review-codex-router/SKILL.md` and `.agents/skills/review-codex-router/references/*.md`;
- `.agents/skills/sunstack-review-checks/**`;
- `review/sunstack.lint.json`, `review/rules/review.rules.json`, and (whenever credentials would be in scope) `review/**`.

**Edits to policy or `review/**`** (adopted in [AGENTS.md](AGENTS.md#reviews-automations-and-skills)): review changes to `AGENTS.md`, `REVIEW.md`, `review/**`, `.agents/skills/review-codex-router/**`, or `.agents/skills/sunstack-review-checks/**` separately as proposed policy against the policy revision's rubric and `AGENTS.md`. If the same branch also edits Rust under `crates/`, **never run candidate-owned `review/**` tooling with `OPENROUTER_API_KEY`**: satisfy `R001`–`R004` with either the policy revision's runner or a manual audit of every changed Rust file against the policy revision's `R001`–`R004`, and run candidate `review/**` validation strictly credential-free (`env -u OPENROUTER_API_KEY`).

## Routing

List touched paths with `git diff --no-renames --name-only <policy-revision>..<target>` and apply every matching row.

`CI Gate` is a required check on `main` and runs formatting, Clippy, Rust file-size limit, module cycles, crate layer and test-support policies, SQLx offline metadata, TUI input ownership, Specta production exclusion, Worker WASM/native artifact guards, and workspace/workerd tests. Authors do not duplicate hand receipts for checks `CI Gate` already runs: report **`CI Gate` green on this commit**, plus [the preview](VERIFICATION.md#the-preview-first) (when applicable), the tests named by the design, and the affected feature/component checks from [VERIFICATION.md](VERIFICATION.md#which-features-to-check).

| Area & changed paths | What to read (at the policy revision) | Proof the author supplies |
| --- | --- | --- |
| **Central, storage, SQL & wire contracts:** `crates/collaboration-central-*/**`, `crates/sqlx-durable-object*/**`, `crates/fleet-*/**`, `crates/central-*/**`, `crates/workspace-*/**`, `crates/message-board/**`, `crates/agent-automation/**`, `crates/switchboard-*-store/**`, `crates/switchboard-session-log/**`, `crates/codex-router-state/**`, `crates/sqlite-storage-maintenance/**`, `crates/ui-preference-store/**`, `**/migrations/**`, `**/*.sql`, `.sqlx/**` | [storage-and-central-parity.md](.agents/skills/review-codex-router/references/storage-and-central-parity.md) (and [di-and-pq-cryptography.md](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md) for portable protocol/signing crates) | `CI Gate` green; filled-store upgrade test on any migration or stricter stored-row read; `EXPLAIN QUERY PLAN` + 100 vs 5,000 row receipt for PR-changed SQL per [VERIFICATION.md](VERIFICATION.md#changed-paths-and-mandatory-verification); Tokio + `workerd` conformance when Central behavior changes; [preview](VERIFICATION.md#the-preview-first) and affected [feature checks](VERIFICATION.md#which-features-to-check) |
| **Protocols, custody, signing, TLS & links:** `crates/central-link-*/**`, `crates/central-person-link*/**`, `crates/approval-request-protocol/**`, `crates/state-machine-core/**`, `crates/switchboard-router-broker/**`, `crates/switchboard-local-peer-auth/**`, `crates/switchboard-outbound-tls/**`, `crates/codex-router-secret-store/**`, `crates/interactive-session-token-file/**`, or any auth, signing, TLS, key, ticket, digest, or session-lifecycle change | [di-and-pq-cryptography.md](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md) | `CI Gate` green; positive and negative behavioral tests for each changed custody/auth/TLS guard under production features; mixed-version check for wire changes; affected feature checks |
| **Host, CLI, proxy, accounts, harnesses, MCP & architecture:** `crates/codex-router-host/**`, `crates/codex-router-cli/**`, `crates/router-clock/**`, `crates/switchboard-*/**`, `crates/collaboration-*/**`, `crates/agent-collaboration/**`, `crates/agent-session-inventory/**`, `crates/acp-*/**`, `crates/codex-*/**`, `crates/claude-*/**`, `providers/claude-acp/**`, `crates/provider-*/**`, `crates/session-*/**`, `crates/vendor-protocol/**`, `crates/*-account-adapter/**`, `crates/workspace-architecture-check/**`, `architecture/**`, `Cargo.toml`, `Cargo.lock`, `deny.toml`, `clippy.toml`, `scripts/cargo_debug_signing_runner.sh`, `docs/upstream-workarounds/**` | [architecture-and-runtime.md](.agents/skills/review-codex-router/references/architecture-and-runtime.md) | `CI Gate` green; affected crate tests (and `pnpm --dir providers/claude-acp` checks when `providers/claude-acp/**` changes); `node review/src/review-checks.ts` nudges inspected for changed Rust files; [preview](VERIFICATION.md#the-preview-first) and affected [feature checks](VERIFICATION.md#which-features-to-check) (`tools`, `sessions`, `approvals`, `time`, `board`) |
| **Terminal UI:** `crates/*-tui/**`, `prototypes/ux_prototype/**` | [architecture-and-runtime.md §5](.agents/skills/review-codex-router/references/architecture-and-runtime.md#5-terminal-ui-layout-and-input-ownership) | `CI Gate` green; affected TUI tests and [compiled TUI journeys](.agents/skills/verify-codex-router/references/tui-journeys.md) when presentation changes |
| **Verification, test support, review, skills, release, CI & docs:** `review/**`, `REVIEW.md`, `verification/**`, `crates/*-test-support/**`, `crates/node-test-fixture/**`, `crates/tailnet-verification-host/**`, `scripts/verification/tui/**`, `.agents/skills/**`, `.claude/skills/**`, `agent-skills/**`, `RELEASE.md`, `VERIFICATION.md`, `.github/**`, `scripts/**`, `docs/**` | [verification-and-hygiene.md](.agents/skills/review-codex-router/references/verification-and-hygiene.md) | `CI Gate` green; matching package checks (`pnpm --dir review` / `verification` / `scripts/verification/tui` or shell tests for `scripts/**`); symlink & three-surface public hygiene check |
| **Any other path** | [verification-and-hygiene.md](.agents/skills/review-codex-router/references/verification-and-hygiene.md) (and the next relevant reference) | Smallest check deciding the change's claim plus three-surface public hygiene check |

## Core blocking invariants

These repository-wide rules come from [AGENTS.md](AGENTS.md) and adopted owner decisions:

- **Upgrades keep existing data.** Never drop, hide, or lock out existing rows without explicit owner approval; never edit a shipped migration; prove migrations and stricter stored-row reads on a store filled as the last production release leaves it; one bad record must not hide good ones on display.
- **No stand-ins or legacy carry-over.** No interim bypasses around approvals, Central sessions, or session secrets; no old request-form shims; no readers or migrations for `0.1.125` data.
- **Portability (`D175`) and cryptography (`D130`, `D169`, `R11`).** Keep shared cores free of OS calls, ambient clocks, and randomness; inject platform ports at host roots; use ML-DSA-65, hybrid TLS `X25519MLKEM768` (with P-256 HelloRetryRequest fallback), AES-256-GCM, and SHA-512/HKDF-SHA512/HMAC-SHA512 (exact exceptions in `AGENTS.md`).
- **Harness-native auto mode (`D184`).** Auto mode and tool/shell approvals belong to each harness natively; never inject Router-side `PreToolUse` hooks or shell/folder classifiers.
- **Workspace standards.** Rust files ≤ 1,000 physical lines (24 Oct rule), `unsafe_code = "forbid"`, no Python written in this repo, UUIDv7 for generated IDs, boolean-only SQL `CHECK` constraints with strict two-sided Rust validation, and `iocraft` layout primitives only in TUI crates.
- **Honest, falsifiable tests (`D192`).** Tests named by the design must be able to fail for the wrong behavior and exercise the real guarded boundary; never clone, break, recompile, and restore product code to show sensitivity.
- **Public-repo hygiene.** Zero secrets, credential URIs, account/database IDs, private machine names, or local user paths across diff lines, commit messages, and PR body.

## The rules

### Time

Code takes time from one injected clock, created once and passed down (the
`RuntimeClock` in `router-clock`). New code takes every clock read, sleep and
timeout from that clock, including `router_clock::timeout` for a bounded wait;
that is the Time rule in [AGENTS.md](AGENTS.md#time). These checks flag only the
subset a reviewer most needs to see: tests that need real time to pass, and
production code that makes its own clock or times its own state from the system
clock. An example marked "Not flagged by this check" is outside what the check
looks for; it is not an exception to the Time rule.

#### Test files

Check: `review.time.test_file_waits_on_real_time` (R001).

A test file never needs real time to pass: it drives the injected clock or waits on an event instead. <!-- R001 -->

Bad: a test sleeps until an expiry it is checking arrives.

```rust
#[tokio::test]
async fn invite_expires() {
    let invite = registry.issue_invite(Duration::from_secs(2));
    std::thread::sleep(Duration::from_secs(3));
    assert!(registry.redeem(invite).is_err());
}
```

Not flagged by this check: a deadline that only bounds a wait for an event, or `#[tokio::test(start_paused = true)]` advancing virtual time.

```rust
#[tokio::test]
async fn delivery_is_announced() {
    let mut events = hub.subscribe();
    hub.deliver(message());
    let event = router_clock::timeout(&*clock, WAIT_LIMIT, events.recv()).await;
    assert!(matches!(event, Ok(Some(Event::Delivered { .. }))));
}
```

#### Tests inside production files

Check: `review.time.inline_test_waits_on_real_time` (R002).

A test inside a production file never needs real time to pass: it drives the injected clock or waits on an event instead. <!-- R002 -->

Bad: an inline test sleeps until a lease runs out.

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn lease_lapses() {
        let lease = Lease::grant(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(80));
        assert!(lease.has_lapsed());
    }
}
```

Not flagged by this check: a fixed fixture timestamp building test data without waiting for time to move.

#### Production code

Check: `review.time.production_decides_on_system_clock` (R003).

Production code never makes its own clock source, and never drives the system's own expiry, lifetime or schedule state from the system clock. <!-- R003 -->

Bad: handing out system time or computing an expiry from `Instant::now()` / `SystemTime::now()`.

```rust
let cursor = Cursor { expires_at: Instant::now() + CURSOR_LIFETIME, ..cursor };
```

Not flagged by this check: a socket wait bound (`tokio::time::timeout`, though new code should use `router_clock::timeout`). Good: `row.recorded_at = clock.utc_now();`.

### Host crate

Check: `review.crate.file_within_stated_job` (R004).

The `codex-router-host` crate only builds components and injects them: no session logic, state machine, stored or wire type, or SQL lives in it, and a module is added to it only if it constructs or wires something. <!-- R004 -->

Source: [AGENTS.md, Host Crate Thinness](AGENTS.md#host-crate-thinness). The file selector in [source-file.yml](review/evidence/rules/source-file.yml) excludes `**/*_test.rs`, `**/*_tests.rs`, `**/*_tests/**`, `**/test_support/**`, and `**/lib.rs`; read excluded Host files manually.

### Manual rules (Owner-adopted)

#### SQLITE-COST-01 (blocking manual rule)

- **Handle.** `SQLITE-COST-01`
- **Trigger.** Any SQL query, index, or schema statement added or changed in a path matching the [sqlite-query-cost row](VERIFICATION.md#changed-paths-and-mandatory-verification).
- **Check (Blocking).** Trace each PR-changed call for unexplained scans, N+1 loops, unbounded deletes/sorts, or work proportional to unrelated or other users' rows, and verify the Verifier's raw `EXPLAIN QUERY PLAN` and 100 vs 5,000 row measurements per [sqlite-query-cost.md](.agents/skills/verify-codex-router/references/sqlite-query-cost.md). Untouched pre-existing queries belong to a separate pass unless the PR regresses them.
- **Source.** Owner ruling of 2026-12-22 and `D208` (2026-12-25).
- **Insufficient.** A nightly benchmark for a different query, or counts without raw `EXPLAIN QUERY PLAN` output.
- **Retire.** When an automated required gate checks query plans and row scaling on every changed SQL statement.

#### CENTRAL-SEC-01 (blocking manual rule)

- **Handle.** `CENTRAL-SEC-01`
- **Trigger.** Adding, renaming, removing, or changing reachability to `.secret(...)` in `crates/collaboration-central-cloudflare/src/**`, or editing `cloudflare.config.ts`, `cloudflare-link.config.ts`, or `RELEASE.md`.
- **Check (Blocking).** At PR review: list every newly required or changed secret name per Worker (`central` / `central-link`) in the PR description or receipt (zero values) with its operator provisioning step; keep Central/Sign-in KEKs zero-escrow under `D181`; require three-lineage security review (`D171`) plus Hegel/Turmoil proof on `D181` dual-slot KEK custody changes; keep `RELEASE.md` edits consistent with `§1.5`, `§3.4`, `§3.6`, and `§4`. All staging and production cutover secret/custody evidence belongs in [RELEASE.md](RELEASE.md#15-code-derived-required-secrets-and-release-receipt), not repeated here.
- **Source.** Owner Review `47554f68` (`D-PH-1`, `D-PH-4 Option A`) and `D181`.
- **Insufficient.** Equal binding counts alone without derived secret names.
- **Retire.** When CI statically verifies `.secret(...)` parity and the deploy gate blocks missing secrets automatically.

#### CLI-AUTH-01 (blocking manual rule)

- **Handle.** `CLI-AUTH-01`
- **Trigger.** Adding or changing Switchboard/Central user-facing CLI login under `crates/codex-router-cli/src/central_command/**`, `crates/central-person-link-client/src/**`, or a new user-facing Central login command (excludes third-party provider logins such as `provider_account_login.rs`).
- **Check (Blocking).** Support remote/headless login via RFC 8628 `/device` when a browser cannot reach `127.0.0.1`, with 15-minute passkey/2FA step-up (`switchboard` server proof), manual entry of the 8-character `user_code`, and `verification_uri_complete` omitted.
- **Source.** Owner Review `47554f68` (`D-PH-2`, `B1 = 1a + 2a`).
- **Insufficient.** Same-machine `127.0.0.1` loopback callback tests alone.
- **Retire.** When loopback-only user CLI login is retired and CI enforces non-loopback `/device` end-to-end.

#### PROOF-REAL-01 (blocking manual rule)

- **Handle.** `PROOF-REAL-01`
- **Trigger.** Any change whose diff touches paths routed to a required check in [VERIFICATION.md](VERIFICATION.md#which-features-to-check) (`#which-features-to-check` or `#changed-paths-and-mandatory-verification`) or a design-named proof obligation, excluding changes that alter no behavior a person or an agent can observe (such as docs-only, test-only, or comment-only diffs, declared in the receipt).
- **Check (Blocking).** Confirm every required check for the touched paths ran against the candidate commit with its command, exit code, and observed result reported. Omitting a required check—even when written down as a named gap or accepted by the Lead—blocks merge. Only an explicit owner waiver excuses a missing run with the real agent programs.
- **Source.** Owner decision, 28 December 2026 (writing down a gap is not enough for required proof); [VERIFICATION.md](VERIFICATION.md#which-features-to-check); misses `8b337c7d7e`→`73ae723cfd` (omitted live Antigravity check left duplicate MCP tools) and `19cd3fcdd0`→`03563fe647` (omitted live Codex reload check lost Router MCP tools).
- **Insufficient.** A named gap or "runs on staging before release" note (even if accepted by the Lead); `notRun` or skipped rows; or local unit, fake-server, or fixture tests standing in for a required real-program or boundary check.
- **Retire.** When a required merge gate verifies that every path-matched verification receipt for the candidate commit passed with no unwaived `notRun` rows.

#### PREVIEW-01 (blocking manual rule)

- **Handle.** `PREVIEW-01`
- **Trigger.** Any change under `crates/**` (excluding test-only files, `crates/*-test-support/**`, `crates/node-test-fixture/**`, `crates/tailnet-verification-host/**`, and `crates/workspace-architecture-check/**`), `providers/**`, `agent-skills/**`, or `verification/preview/preview-tui*.ts` that alters behavior a person or an agent uses in the Router, Central, website integration, or app client.
- **Check (Blocking).** Confirm the loopback preview in [VERIFICATION.md](VERIFICATION.md#the-preview-first) (`node verification/preview/preview.ts run`) passed on the PR's final commit (`commits.router` matches `HEAD`, clean checkout with `dirty: false`, exit `0`, `failed: 0`, and `missingRequired` empty per `verification/preview/preview-required.ts`). Follow [VERIFICATION.md](VERIFICATION.md#the-preview-first) and [verification/preview/REVIEWER.md](verification/preview/REVIEWER.md) for how it runs. Only an explicit owner waiver excuses a missing run with the real agent programs.
- **Source.** Owner decision, 28 December 2026 (feature preview running on each PR so Verifier and Reviewer check the running product, building on the 27 December 2026 owner decision that the preview is for agents to run verification); [VERIFICATION.md](VERIFICATION.md#the-preview-first) (PR #767 `699002a6bf`); misses `60b595f6c2`→`dd1999d581` (reopened Antigravity session dropped saved `auto` mode), `8b337c7d7e`→`73ae723cfd` (Router-started Antigravity session had duplicate MCP tools), and `19cd3fcdd0`→`03563fe647` (Codex reload lost Router MCP tools).
- **Insufficient.** A preview run on an earlier commit or a dirty tree (`--allow-dirty`); a report with `failed > 0`, non-empty `missingRequired`, or any required check marked `notRun` (such as omitting live provider flags or passing `--skip-tui-walk` when required); unit, integration, or fake-server tests alone; or a Lead-accepted named gap.
- **Retire.** When a required merge gate runs `node verification/preview/preview.ts run` on the PR's final commit with real agent programs and blocks merge on any failed or missing required check, or when the owner retires the preview gate.

#### Watch items (non-blocking until adopted)

*(None currently.)*

## What the author's proof report contains

- Tested commit SHA and confirmation that **`CI Gate` is green** on that commit (or exact local equivalents plus any unrun platform gap).
- The [preview](VERIFICATION.md#the-preview-first) report (when applicable), the checks named by the design, and the affected feature/component checks from [VERIFICATION.md](VERIFICATION.md#which-features-to-check), with exact commands, exit codes, observed results, and every unrun boundary named honestly (`notRun` is never a pass).
- For Rust PRs, `node review/src/review-checks.ts` summary (or manual audit against the policy revision on combined policy+Rust PRs), without pasting raw local paths into public text.

## Not findings

Do not report these unless the change breaks their stated condition:

- `jiff-croner` (`jiff = "=0.2.37"`) confined strictly inside private `crates/agent-automation/src/timing_calculation/croner_seam.rs` using `jiff-tzdb = "=1.0.0"` (UW-21), or uncompiled `jiff-tzdb` 0.1.8 in `Cargo.lock` from `serde_with`.
- `hyper`/`tungstenite` directly in `codex-router-proxy` and `tokio-tungstenite` directly in harness connections (`AGENTS.md`, "Servers And HTTP").
- `#[cfg(any(test, feature = "keychain-test-guard"))]` failing closed with `TestKeychainAccessForbidden` in test builds.
- Test-only `allow-expect-in-tests` / `allow-unwrap-in-tests` / `allow-panic-in-tests` / `allow-indexing-slicing-in-tests` in root `clippy.toml`.
- Fixed fixture timestamps and `#[tokio::test(start_paused = true)]`.
- An unchanged `[workspace.package].version`. It advances only when a release is cut ([AGENTS.md](AGENTS.md#release-and-homebrew-distribution)).

## Severity

**Blocking.** Merge waits until fixed or waived by the owner:

- The change does not do what it is for, or breaks something that a person or agent uses.
- Breaks an adopted design obligation, owner decision, core blocking invariant, confirmed `R001`–`R004` rule, or manual blocking rule (`SQLITE-COST-01`, `CENTRAL-SEC-01`, `CLI-AUTH-01`, `PROOF-REAL-01`, `PREVIEW-01`).
- Weakens a test so it cannot fail for the wrong behavior, or omits a required proof check (see [PROOF-REAL-01](#proof-real-01-blocking-manual-rule) and [PREVIEW-01](#preview-01-blocking-manual-rule)).
- Leaks any secret, credential URI, private machine name, account/database ID, or local path in diff, commit messages, or PR body.

**Non-blocking.** Record it; does not block merge:

- Naming, comment, or readability improvements that leave behavior and contracts unchanged.
- An unhandled `review-checks.ts` nudge or unevaluated item that has not been confirmed as a real `R001`–`R004` violation (remember: nudges have `severity: warn` and are leads to inspect; a confirmed `R001`–`R004` violation is Blocking).
- Documentation drift outside the changed surface unless it hides a Blocking defect.

"I would write it differently" is not a finding. Every finding names `path:line`, its rule/source, and the wrong behavior or exposure.

## What a nudge means

A nudge is a reason to look, not a verdict (`severity: warn`). Confirm or dismiss each finding/uncertain/unavailable item by reading the code at its line. Exit 1 from `review-checks.ts` means the checks could not run or finish.

## Running the checks

From the repository root after `pnpm --dir review install --frozen-lockfile`:

```sh
node review/src/review-checks.ts --base origin/main --head HEAD
```

Judged checks read `OPENROUTER_API_KEY` from the secret manager; without it they report unavailable and print the equivalent `sunstack lint --config review/sunstack.lint.json <files>` command. Never paste raw output containing absolute local paths into public GitHub text.

## Adding a rule

A new rule is measured before it is trusted (`skill-rules-authoring`); [`review/README.md`](review/README.md#adding-a-rule) lists the files and order.
