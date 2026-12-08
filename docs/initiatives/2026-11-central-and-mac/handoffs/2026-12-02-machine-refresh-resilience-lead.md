# Commission: Machine Refresh-Token Resilience Fix (`switchboard-public`)

- **Date:** 2026-12-02
- **Commissioner:** 🦁 Initiative Lead (`antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
- **Worktree:** `/Users/shravansunder/code/projects/switchboard-public.fix-machine-refresh-resilience` (branch `fix/machine-refresh-resilience` from `origin/main` @ `d46a7bc37`)
- **Owner Mandate (2026-12-02):** *"ok lets fix immediately — make sure fixes are validated by a different agent family and understood as problems."*

## 1. Confirmed Production Incident & Ground-Truth Evidence

Both enrolled production Macs (`Sunbook` and `Sunclaw`, running `codex-router v0.1.176`) spontaneously and permanently terminated their Central enrollments with `state = "ended"`, `why = {"kind":"refreshRefused"}` with **zero owner revocation**:

1. **Prod `Sunbook` (`~/.codex-router/machine_local.sqlite` + prod D1 `switchboard-sign-in-prod`, read-only metadata):**
   - Enrolled `2026-11-30 14:34:11Z`. Rotated cleanly every 5 minutes (`550` rows in `oauthRefreshToken`: `549` revoked, **row #550 `01a236ab-f647-7fd9-b095-70e1224da05f` STILL ACTIVE** with `created_utc = 2026-12-02 12:12:48Z`, `rotated_utc = null`, `revoked_utc = null`, `expires_utc = 2027-01-01`).
   - `oauthClient.disabled = 0` (STILL ENABLED).
   - At `2026-12-02 12:17:50Z` (5m 02s after row #550), `Sunbook` sent active row #550, received `400 invalid_grant` **without D1 rotating/revoking row #550 and without disabling `oauthClient`**, and permanently ended enrollment (`enrollment_generation = 551`, `why = {"kind":"refreshRefused"}`).
2. **Prod `Sunclaw` (prod D1 `switchboard-sign-in-prod`, read-only metadata):**
   - Enrolled `2026-11-30 14:34:23Z`. Rotated cleanly `178` times every 5 minutes (`177` revoked, **row #178 `01a23004-87be-7b1a-9b92-0cb441dff2b7` STILL ACTIVE** at `2026-12-01 05:12:11Z`, `rotated_utc = null`, `revoked_utc = null`).
   - `oauthClient.disabled` stayed `0` until owner re-enrolled `Sunclaw` on `2026-12-02 12:33:32Z`.

## 2. Exact Problems Identified (Understand First, Then Design & Fix)

Read these decisive source files before designing:
- `packages/sign-in-core/src/better-auth/machine-token-contributor.ts` (lines 54–62)
- `packages/sign-in-core/src/better-auth/machine-token-release.ts` (lines 23–60)
- `packages/sign-in-core/src/better-auth/provider-configuration.ts` (lines 414–446)
- `packages/sign-in-core/src/better-auth/authorization-fenced-adapter.ts` (line 24)
- `packages/sign-in-core/src/better-auth/provider-request-state.ts` (line 39)
- `packages/sign-in-core/src/storage/machine-client-store.ts` (lines 99–160)
- Client reference (read-only): `/Users/shravansunder/code/projects/codex-router.m2-impl/crates/switchboard-machine-enrollment/src/renewal_machine.rs` (lines 329–353)

### Four Coupled Defects to Understand and Resolve Together

1. **Defect A (PROVEN PROD KILLER ON BOTH MACS) — Zero clock-skew tolerance across two Cloudflare isolates + terminal `400 invalid_grant` on internal/clock/release-fence faults:**
   - `machine-token-contributor.ts:57` throws `APIError('BAD_REQUEST', { error: 'invalid_grant' })` whenever `decision.decidedAt > now` (even 1 second of clock skew or Cloudflare Worker `Date.now()` I/O freeze between `switchboard-auth` and `switchboard-central-link` DO!) — BEFORE Better Auth rotates the refresh token and WITHOUT disabling `oauthClient`.
   - `machine-token-release.ts:38-40,55-59` has the exact same zero-skew checks (`claims.iat > now`, `now < props.state.decidedAt`) AND its `catch` turns EVERY internal/release-fence/signing error into `400 { error: 'invalid_grant' }`.
   - On `codex-router` (`renewal_machine.rs:343-345`), ANY `400 invalid_grant` permanently terminates the Mac's enrollment (`EnrollmentEnd::RefreshRefused`), whereas `503 temporarily_unavailable` retries safely!
   - **Design invariant:** Tolerate small bounded cross-isolate clock skew (e.g., few seconds) cleanly where cryptographically safe, AND NEVER emit terminal `400 invalid_grant` for internal clock-skew, release-fence, or transient signing/storage faults — reserve `400 invalid_grant` strictly for genuine invalid/revoked/reused/refused grants, and return `503 temporarily_unavailable` (`Retry-After`) for internal/transient failures.
2. **Defect B (LATENT TICKING TIME BOMB, found by Sol `01a236c0`) — Non-atomic D1 rotation + zero-grace reuse family deletion:**
   - D1 adapter disables transactions (`authorization-fenced-adapter.ts:24`); Better Auth retires the predecessor, inserts the successor separately, and signs the JWT in parallel. A dropped HTTP response after D1 commit, overlapping refresh, or failed successor/release leaves the Mac holding a spent token; retrying triggers Better Auth's zero-grace reuse detection (`refreshTokenReuseInterval = 0`) which deletes the entire refresh-token family!
   - **CRITICAL TRAP (Sol verified in Better Auth `1.7.11` `introspect-B-5vOvYK.mjs:2160-2178`):** Enabling Better Auth's `refreshTokenReuseInterval` flag alone WILL STILL FAIL because Better Auth's cached-response branch skips `contributeMachineTokenClaims`, leaving `provider-request-state.ts:39` without `granted` state so `machine-token-release.ts:23` rejects Better Auth's cached replay as `400 invalid_grant`!
   - **Design goal:** Make machine refresh rotation atomic and idempotently retryable within a short bounded retry window (validating prepared mint before spending predecessor, committing retirement + successor + retryable replay cleanly through the machine release fence, while preserving reuse detection outside the retry window).
3. **Defect C (12x AMPLIFIER) — Machine access-token TTL clamped to 5 minutes (`min(300, 3600)`):**
   - `provider-configuration.ts:419,427` sets `accessTokenExpiresIn: 300` while `machineAudience` sets `accessTokenTtl: 3600`. Better Auth takes `min(300, 3600) = 300s`, causing 288 rotations/day instead of 24/day. Evaluate and resolve whether machine tokens should honor `3600s` (or document exact tradeoff if kept shorter, checking `codex-router`'s `1..=3_600` acceptance window in `sign_in_answers.rs:159` and Central's `grantExpiresAt <= decidedAt + 3600`!).
4. **Check for any 5th trigger:** Double-check during your initial problem analysis whether any other path in `sign-in-core` or `sign-in-host-cloudflare` could return `400 invalid_grant` before touching `oauthRefreshToken` with `oauthClient.disabled = 0` (e.g., D1 read-after-write consistency / `first-primary` session bookmarking, form validation, or Better Auth client lookup).

## 3. Shared-Surface Lock & Governance Rules

- **Allowed paths:** `packages/sign-in-core/src/better-auth/**`, `packages/sign-in-core/src/machine-login/**`, `packages/sign-in-core/src/response-release/**`, `packages/sign-in-core/src/storage/**`, `packages/sign-in-test-support/**`, and `docs/specs/2026-12-02-machine-refresh-resilience.md` (plus `tmp/` reports). Do NOT edit `packages/switchboard-ui/**` or `packages/sign-in-core/src/pages/**` (owned by UI Lead).
- **Mandatory Problem Understanding First:** Write `docs/specs/2026-12-02-machine-refresh-resilience.md` (concise problem statement, exact production evidence, design invariants, and verification oracle table) BEFORE commissioning the Implementer.
- **Mandatory Cross-Family Validation (`practices-manage-agents` — ZERO waivers):**
  - **🦁 Lead (you):** Claude Opus `high` (`claude-local`)
  - **🐒 Implementer:** **OpenAI Sol (`gpt-6.2-sol high`, `codex-local` Sidekick)** — separate session, `complete-design` commission on your design doc.
  - **🔬 Verifier:** **Gemini Neon (`gemini-4-neon high`, `antigravity-local` Sidekick)** — **different family from Implementer (`Gemini != OpenAI`)**! Must prove on real workerd + D1:
    1. Cross-isolate clock skew (`decision.decidedAt = now + 2s` and `claims.iat = now + 1s`) succeeds cleanly without `invalid_grant`.
    2. Severe/invalid clock skew or internal release-fence/signing fault returns `503 temporarily_unavailable` (NEVER `400 invalid_grant`) and leaves the active refresh token intact.
    3. Dropped-response retry (re-sending spent predecessor within retry window) returns the committed successor cleanly through `machine-token-release.ts`.
    4. Overlapping concurrent refreshes do not destroy the enrollment family.
    5. Genuine reuse outside the retry window and genuine Central revocation (`enrollmentNotActive`/`superseded`/`idleExpired`) STILL refuse with `400 invalid_grant` and revoke/disable as required.
  - **🔎 Independent Reviewer:** Fresh zero-history **Gemini Neon `high`** (or **Claude Opus `high`**) Sidekick — **different family from OpenAI Sol Implementer!**
- **Zero production deploys:** Open the PR on `agentswitchboard/switchboard` once Lead acceptance + Verifier PASS + Reviewer CLEAN + CI green are complete, and write your full 4-Receipt handback to `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-02-machine-refresh-fix-handback.md` (note: Sunbook's Central enrollment is currently `ended`, so save receipts locally until Central board sync resumes).
