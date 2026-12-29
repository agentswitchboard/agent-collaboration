---
name: review-codex-router
description: "Repository review criteria for codex-router diffs and PRs: route changed paths to architecture/runtime, SQLite/central parity, signing/keychain safety, TUI, verification, and public-hygiene checks. Use with the commissioned review procedure; not for running automated nudges (sunstack-review-checks) or live target journeys (verify-codex-router)."
---

# Review a codex-router change

Load `AGENTS.md`, [REVIEW.md](../../../REVIEW.md), this skill, the matching references that `REVIEW.md` routes to, `.agents/skills/sunstack-review-checks/**`, `review/sunstack.lint.json`, and `review/rules/review.rules.json` at the policy revision (`<policy-revision>`) defined in [Where the rules are read from](../../../REVIEW.md#where-the-rules-are-read-from) using `git show <policy-revision>:<path>`. Never load rules through candidate worktree links.

- **Who owns what.** The commissioned review procedure (`role-reviewer` / `practices-review`) owns check selection, independence, and the report. Running automated Rust nudges belongs to [sunstack-review-checks](../sunstack-review-checks/SKILL.md); running live journeys belongs to [verify-codex-router](../verify-codex-router/SKILL.md). Report any conflict between sources instead of settling it quietly.
- **Proposed policy / combined policy + Rust edits.** Follow the single rule in [REVIEW.md, Where the rules are read from](../../../REVIEW.md#where-the-rules-are-read-from) (never run candidate `review/**` tooling with `OPENROUTER_API_KEY`).

## Workflow

1. **List touched paths.** Run `git diff --no-renames --name-only <policy-revision>..<target>` and match every path to all matching area rows in [REVIEW.md](../../../REVIEW.md#routing) (including the catch-all row so zero paths go unchecked).
2. **Load only the matching references at the policy revision:**
   - **Central, storage, SQL, migrations, wire contracts:** [references/storage-and-central-parity.md](references/storage-and-central-parity.md)
   - **Portable protocols, broker custody, signing, TLS, session lifecycle:** [references/di-and-pq-cryptography.md](references/di-and-pq-cryptography.md)
   - **Host, CLI, proxy, accounts, harnesses, MCP, architecture, signing scripts, TUI:** [references/architecture-and-runtime.md](references/architecture-and-runtime.md)
   - **Verification, review, skills, release, CI, docs, fallback, or any behavioral change:** [references/verification-and-hygiene.md](references/verification-and-hygiene.md)
3. **Rebuild the obligation.** Open the governing spec, ADR, or owner words cited by the change; inspect `<target>` source directly rather than trusting summaries.
4. **Check proof and hygiene.** Confirm required `CI Gate` is green on `<target>`, [the preview](../../../VERIFICATION.md#the-preview-first) (when applicable), the design's tests, and matching [feature/component checks](../../../VERIFICATION.md#which-features-to-check) ran honestly (with `notRun` never counted as a pass), tests can fail for the wrong behavior (`D192`), and diff, commit messages, and PR body pass three-surface public hygiene.
5. **Grade findings.** Every finding cites repo-relative `path:line` on `<target>`, rule/source, wrong behavior or exposure, and `Blocking` vs `Non-blocking` per [REVIEW.md](../../../REVIEW.md#severity). Report checked and unchecked surfaces honestly.

## Evidence boundaries

- Required `CI Gate` covers formatting, Clippy, Rust file size, module cycles, crate layers/test-support policies, SQLx offline metadata, TUI input ownership, Specta production exclusion, and Worker/native artifact guards — do not ask for duplicate hand receipts once `CI Gate` is green.
- Static checks prove structural or schema compatibility, never runtime behavior.
- Local unit/PBT/`turmoil`/`workerd` suites prove local deterministic behavior only, never hosted Cloudflare, separate-Mac, or live-provider acceptance.
- Automated `review-checks.ts` nudges (`severity: warn`) are leads to inspect, never verdicts. Keep review scratch and raw paths outside Git and public text.

## Keep the criteria current

When a diff changes one of the sources below, check whether the matching review reference needs an update in the same PR (or report stale criteria as `Non-blocking` unless it hides a `Blocking` defect):

| If the diff changes | Re-check |
| --- | --- |
| `switchboard-router-broker`, `switchboard-local-peer-auth`, `codex-router-secret-store`, or a `D130`/`D169` exception | [di-and-pq-cryptography.md](references/di-and-pq-cryptography.md) |
| `review/sunstack.lint.json`, `review/rules/review.rules.json`, or `R001`–`R004` | [REVIEW.md](../../../REVIEW.md#the-rules) and `review/` tests |
| `.secret(` reads in `crates/collaboration-central-cloudflare/src/**` or `RELEASE.md` cutover gates | `CENTRAL-SEC-01` in [REVIEW.md](../../../REVIEW.md#central-sec-01-blocking-manual-rule) and [storage-and-central-parity.md](references/storage-and-central-parity.md#central-sec-01) |
| User-facing Central CLI login (`central_command/**`, `central-person-link-client/**`) | `CLI-AUTH-01` in [REVIEW.md](../../../REVIEW.md#cli-auth-01-blocking-manual-rule) |
| `docs/upstream-workarounds/uw-21-croner-jiff-0-2-seam.md`, `croner_seam.rs`, `keychain-test-guard`, or `scripts/cargo_debug_signing_runner.sh` | [architecture-and-runtime.md](references/architecture-and-runtime.md) |
| `crates/workspace-architecture-check/**`, `architecture/module-cycle-baseline.json`, or `verification/tooling/check-*.ts` | [architecture-and-runtime.md](references/architecture-and-runtime.md) or [storage-and-central-parity.md](references/storage-and-central-parity.md) |
| `.agents/skills/verify-codex-router/SKILL.md` or `references/open-routes.md` | [verification-and-hygiene.md](references/verification-and-hygiene.md) |
| `VERIFICATION.md`, `verification/preview/preview-required.ts`, or `.github/workflows/**` (`CI Gate` coverage) | [REVIEW.md#routing](../../../REVIEW.md#routing) and `PREVIEW-01` |

## Not this skill's job

- Editing candidate product code, running `review-checks.ts` directly (`sunstack-review-checks`), driving live journeys (`verify-codex-router`), or accepting/merging the PR.
