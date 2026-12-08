<!-- Copied by the central Lead on 23 Nov 2026 from the Sign-in Lead's handover file in the sign-in design worktree (tmp/2026-11-23-sign-in-handover.md). The Sign-in Lead wrote it; the central Lead has not yet verified its claims against the code. -->
# Sign-in Lead handover to the central Lead, 23 Nov 2026

From the Sign-in Lead (claude-local `cd5902e2-2105-4472-adde-031ae6496e30`), on the owner's decision of 23 Nov at 22:10 EST: "we dont need 4 leads, 2 is enough." This file holds no secret values, token values or account ids: only names, and where each thing lives. My running log, newest last, is `agent-vm.design-portal-remediation/docs/wip/sign-in-lead-state.md`.

## 1. Repositories, worktrees, pull requests

**Mac**

| Where | What |
|---|---|
| `~/code/projects/agent-vm.design-portal-remediation` (branch `design/portal-remediation`) | Sign-in designs, review reports and acceptance records under `docs/specs/2026-11-*`, plus my state log. Local commits are unsigned. |
| `~/code/projects/codex-router.design-central-and-mac` (branch `design/central-and-mac`, local only, not pushed by me) | The typed project. Sign-in milestone at `docs/initiatives/2026-11-central-and-mac/projects/2026-11-sign-in/`. My commits tonight: `65ba5021c` (R5), `3e884b392` (V4), `3cf839dfe` (D7–D14), `ffeccd166` (DEL-06 becomes C8 part B, R5/V4 rewritten). Project check: CLI `ad4e2f68…`, `fnm exec --using v26.13.0 pnpm dlx <url> project check docs/initiatives/2026-11-central-and-mac --site-root docs --write`, exit 0. |
| `~/code/projects/switchboard-public` | A clean origin checkout (agentswitchboard/switchboard). |
| `$TMPDIR/agents/2026-11-signin-staging/sb` | A detached worktree of switchboard-public at `794d1483`, used for the staging deploy. It contains the filled private `packages/sign-in-host-cloudflare/wrangler.staging-pair1.jsonc`, which isn't committed and is mode 0600 via umask. Keep it for redeploys; delete it only on the owner's word. |

**Sunclaw** (`ssh sunclaw`)
- Runner dir: `~/code/projects/fleet-access-runner/`, with `packets/`, `handback/` (every helper report and log), and worktrees.
- The Switchboard checkout `b3` has remotes `origin` (agentswitchboard) and `shravan-agent` (the fork that PRs come from).
- Toolchain: `export PATH=/tmp/2026-10-lead-pnpm1033/bin:$PATH`; `mise exec node@24.7.0 -- pnpm ...`.

**Switchboard (agentswitchboard/switchboard, public).**
- Main is `794d1483f1494167118afd36a26373a4fe5a90e8`.
- PRs come from `shravan-agent:<branch>` with `--no-maintainer-edit`.
- Branch protection is strict: to update a branch, merge main into it on Sunclaw, because the update API returns 403 for forks.
- Auto-merge is off.

This week's PRs:

| PR | State | For |
|---|---|---|
| #24 | CLOSED (owner D30) | The approvals relay and CLI (old DEL-06). Branch `feat/approvals-types` kept. |
| #23 | merged 23 Nov | P2b: passkey registration client faults answer 400, not 500 |
| #22 | merged 23 Nov | The Me passkey list read moved to the `other` rate class |
| #21 | merged 23 Nov | Test: N8 `pendingAtClose` flake |
| #20 | merged 23 Nov | Test follow-ups (N4 terminal wait, no wall-clock waits) |
| #19, #17 | merged 22 Nov | AGENTS.md: where the repo is going, change-over |
| #18 | merged 22 Nov | Change-record reader on a mixed page |
| #16 | merged 22 Nov | Me passkey list: Retry on failure |
| #15 | merged 22 Nov | Test: N7 navigation Me wait |
| #14 | merged 22 Nov | Generated central wire types adopted |
| #13 | merged 23 Nov | Machine device login (DEL-02) |
| #12 | merged 22 Nov | Change-record reads complete; sign-in boundary hardening |
| #11 | merged 21 Nov | Navigation shell |
| #10 | merged 21 Nov; #9 closed | Playwright verification driver |
| #8, #1 | merged | Passkey sign-in; organization switching |
| #4, #3 | merged | F1 and F2 Hegel fuzzing |
| #2, #5, #6, #7 | merged 17 Nov | Fixes |

Dropped branch: `feat/engine-admin` (DEL-07, engine relay) at `36d33593`. Never a PR, kept on the fork.

Also filed upstream, with the owner's yes: MasterKale/SimpleWebAuthn#833. `matchExpectedRPID` never settles when the RP ID digest rejects; still present in 14.1.0.

## 2. Staging (Cloudflare pair 1), deployed tonight

- **Worker:** `switchboard-sign-in-staging`, version `72dcc0f0-5fbd-4e12-ad8b-f8d07231d3cd`, from Switchboard `794d1483`, deployed with wrangler from the worktree above.
- **D1:** `switchboard-sign-in-staging-pair1-a01` (`bbfc3bd2-…`), FRESH, with drizzle migrations 0000–0005 applied. The old D1 `d3e30fcf-…` is untouched.
- **Bindings:**
  - `CENTRAL` → `collaboration-central-staging-pair1-a01-signin`;
  - `CENTRAL_LINK` → `collaboration-central-staging-pair1-a01-storage`;
  - rate limits `SIGN_IN_ATTEMPTS` (namespace 2611051) and `AUTH_REQUESTS` (2611052);
  - variable `SIGN_IN_CONFIGURATION`, validated against sign-in's schema before deploy.
- **Secrets, kept on the Worker:** AUTH_SECRET, GOOGLE_*, GITHUB_*, TURNSTILE_SECRET_KEY.
- **Smoke run:**
  - `/.well-known/fleet-login`: 200 with the router client id and link template;
  - `/api/auth/jwks`: 200, one EdDSA key;
  - `/sign-in`: 200.
- **Not observed yet:** anything through CENTRAL. The first call that reaches central is the owner creating the organization.
- **Central's eight variables:** the seven already set and read back by your Operator, plus the NEW `CENTRAL_PERSON_LINK_AUDIENCE` = `<issuer>/audiences/central-person-link`, added at the next central redeploy. Values are in the values file (section 3).
- **Redeploy:**
  1. In the worktree: `mise exec node@24.7.0 -- pnpm build`.
  2. In `packages/sign-in-host-cloudflare`: `pnpm exec wrangler deploy --config wrangler.staging-pair1.jsonc`.
  3. For schema changes first: `pnpm exec wrangler d1 migrations apply DB --remote --config wrangler.staging-pair1.jsonc`.
- **Adding `centralPersonLinkAudience` (C8):** edit the configuration JSON in that wrangler file's `SIGN_IN_CONFIGURATION`, then redeploy.
- **Roll back:** `wrangler rollback 2ff7c875-978b-42f4-a8f7-2d12caa56e8e`, the previous version, on the old D1 binding. Or redeploy any version id from `wrangler deployments list`.
- **Runbook:** `~/dev/fleet-ops/attempts/2026-11-23-staging-pairs/sign-in-pair1/RUNBOOK.md`.

## 3. Private files (paths only)

| Path | Holds |
|---|---|
| `~/dev/fleet-ops/attempts/2026-11-23-staging-pairs/sign-in-values.md` | Every sign-in value per staging pair: issuer, audiences (including person-link), client ids, link template, central's seven names. Hostnames, no secrets. Not committed. |
| `~/dev/fleet-ops/attempts/2026-11-23-staging-pairs/sign-in-pair1/` | `configuration.template.json` (owner email placeholder), `wrangler.template.jsonc`, `RUNBOOK.md` |
| `$TMPDIR/agents/2026-11-signin-staging/configuration.json` (mode 0600) | The filled configuration, which contains the owner's email address |
| `~/dev/fleet-ops/attempts/2026-11-21-account-listing.md` | Cloudflare account inventory as of 21 Nov, including the old staging centrals W07–W11, which were left untouched |
| `~/dev/fleet-ops/owner-steps/2026-11-22-staging-owner-steps.md` | Owner provider steps for staging |
| dev-agents vault, read with `sunvault` | "switchboard google app staging", "Switchboard Github App Staging", "switchboard-auth-secret". Names only. |

## 4. Where the owner's own words live

| File | Section | Date |
|---|---|---|
| agent-vm `docs/specs/2026-10-24-agent-identity/requirements.md` | U1–U26 (identity kinds, member and collaborator, U5 bots, U7 collaborators, U8 workspace pairs, U21 owner-only, U26 organization first), the OD table (OD3 decided 26 Oct) | 24–26 Oct |
| same, `alternatives.md` | 22 decided questions, with who decided each | 24–26 Oct |
| agent-vm `docs/specs/2026-11-02-fleet-access/requirements.source.html` | U-table with his quotes in the Basis column (U6 session to workspace, U15 one owner per truth, U21, U32, U39, U43 step-up, U46 roles) | 2–7 Nov |
| same, `specification.source.html` | R7, R8, R46 (session/workspace/helper), R13, R19, R34, R53, R54, E7, E15, E16, failure tables at :348–349 | 2–7 Nov |
| same, `deliverables/b2-additions.source.html` | "Already decided by you": DPoP at central, intent in the proof (t15a), reusable person token; 8 Nov: server signs admin requests, browser holds no token. These are now overridden by D30. | 6–8 Nov |
| same, `plans/2026-11-12-sign-in-owner-decisions.md` | Sign-in owner decision register | 12–17 Nov |
| agent-vm `docs/specs/2026-11-15-fleet-access-overview/owner-quotes-2026-11-20.md` | Verbatim quotes: allowance tables, navigation, CLI | 20 Nov |
| Typed project `projects/2026-11-sign-in/design-decisions.ts` and `index.html` | D1–D14. D7: approvals need no factor. D8: owner-only until workspace membership. | 20–23 Nov |
| Your project decisions | D23 (Leads decide), D26 (OD3 restored as his), D29 (v0 stubs), D30 (envelope; rip out the types) | 23 Nov |

## 5. Typed milestone `2026-11-sign-in`, real state

| Deliverable | State | Evidence |
|---|---|---|
| DEL-01: change-record reader | accepted | Switchboard 5965c24b and PR #12/#18; acceptance in agent-vm `docs/specs/.../work` |
| DEL-02: machine login on main | accepted | PR #13 at main 33e445db; `docs/specs/2026-11-15-fleet-access-b3/work/lead-acceptance-pr13.md`; V2 observation; CI green |
| DEL-05: values per pair | done in fact, still `planned` in the record | The values file, settled with you 23 Nov. Not marked accepted, because A1 and A2 are open: A1, Google accepting a tailnet name, is only proven by a real Tokio-pair sign-in; A2, the owner adding hosts, is done in fact but not re-recorded. |
| DEL-03: staging, Cloudflare pair | deployed 23 Nov, not accepted | Section 2. Waits on the owner's sign-in and organization creation, then workspace creation and two Mac enrollments. |
| DEL-04: staging, Tokio pair | not started | Values in the file. Needs tailscale serve on Sunclaw, a Node sign-in service and the Turnstile hostname (already added). |
| DEL-06: now C8 part B, the person-link route | in flight, parked | Section 6 |

Today's other accepted work, each with an acceptance file:
- PR #20: `docs/specs/2026-11-19-sign-in-verification-script/work/lead-acceptance-pr20.md`;
- PR #21: same folder, `lead-acceptance-pr21.md`;
- PR #22: same folder, `lead-acceptance-pr22.md`;
- PR #23: `docs/specs/2026-11-23-sign-in-p2b/lead-acceptance-pr23.md`.

Review reports sit beside each one.

## 6. In-flight work, parked

- **C8 part B, the person-link forward route:**
  - Branch: `shravan-agent/feat/person-link`, head `752515b7`. It's a WIP commit I made after stopping the helper; unfinished and UNTESTED. Base main `794d1483`.
  - Design: agent-vm `docs/specs/2026-11-23-sign-in-c8-person-link/design.md`, which matches C8's governing last section.
  - Packet: Sunclaw `packets/c8b/c8b-packet.md`. Partial transcript: `handback/c8b-claude.jsonl`.
  - Files touched so far:
    - new: `person-link-token.ts`, `person-link-claims.ts`, `person-link-signing-plugin.ts`, `central-link-upgrade.ts`, `src/person-link/`;
    - edited: deployment-configuration, person-fleet-token, provider-configuration, person-fleet-authorization-store, worker-machine-link, node-auth-proof-host.
  - Left: the route in the shared handler (browser cookie with Origin, CLI DPoP), the membership check, both hosts' forwarding, all tests and red runs, the full e2e lane, then a review. The live check waits for your part A.
- **Helpers:** none running.
  - Every Sunclaw Claude session was one-shot (`claude -p`), and none holds a wake.
  - c8b was stopped by its PID (TERM) at 23 Nov ~03:2xZ, and its work committed as WIP above.
  - Resumable session ids, if wanted: c8b's is in `handback/c8b-claude.jsonl`; DEL-06's was `4eabfdf5-71a8-4c6d-ad10-32d2feb281fc`.
- **The Codex Reviewer** `01a1fb6c-d403-7c13-9e5f-ca6c4d9f4f64` (codex-local, gpt-6.2-sol xhigh) is idle with no wake. Its reports are in agent-vm `docs/specs/**/work/*review*.md`.
- **Codex Implementer** `01a1f8cc` on Sunclaw: idle; blocked by the provider hardware-key gate until the owner re-authenticates.

## 7. Things only I know

- **Owner provider settings done by hand:**
  - Google client: the existing staging host and the Tokio pair's tailnet host;
  - GitHub staging app: homepage plus 3 callback URLs; GitHub allows only one homepage domain;
  - Turnstile widget hostnames: 127.0.0.1, agent-collaboration.com, localhost, the tailnet host, getagentswitchboard.com (5 of 10).
  - The new `.com` staging host is prepared in GitHub only. It's unused, and every pair-1 value derives from the existing host.
- **His first staging sign-in** is on a fresh database, so he has no factors:
  - Google sign-in works on its own.
  - Creating a workspace, any admin change, and approving a device login (except the very first into an organization with no enrollment) need a second factor from the last 15 minutes (R53).
  - His first factor must be an authenticator app, and setting it up shows recovery codes ONCE; a passkey can be added after (R54).
  - So the order is: sign in, add an authenticator app (save the codes), create the organization, create a workspace, approve Mac 1 (no factor needed if it's the first), approve Mac 2 (factor).
- **Organization id:** pre-configured as `01a20b11-5d7c-713c-8d0e-2dedd37d89d9`, in `organizationIds`. Sign-in only provisions configured organization ids.
- **Sharp edges:**
  - The Me page's passkey read is rate class `other` since PR #22.
  - An N5 navigation stall was seen once on Node, a known follow-up.
  - SimpleWebAuthn hangs on a WebCrypto digest failure (#833).
  - Signed central binaries change SHA on every build, so pin the source commit too.
  - Wrangler deploy logs may echo the configuration. Mine were chmod 600.
  - The old staging centrals W07–W11 still exist. Deleting them is the owner's call.
- **Follow-up list:** agent-vm `docs/specs/2026-11-19-sign-in-verification-script/work/follow-up-pr-items.md`.

## 8. Open questions with the owner, with his last words

1. **U5 and who it covers.** My question was whether the October rule ("member of at most one workspace, admin picks") now covers Switchboard bots, with Router sessions following it via their project. His last words: "yes external bots, or switchobard bots. or our router sesiosn". I asked him to confirm the reading; no answer yet. U5 for Switchboard bots stays labelled as a reading.
2. **Sessions the Router didn't start (his D12, messaging only).** They have no workspace, so unit 4 would cut them off. It's a blocker for unit 4 on your workspace page. No words from him yet.
3. **R4 of the rip-out.** Delete the contract file outright, or shrink it to the three remaining service calls (provision, revisions, DecideMachineToken), still generated? I proposed shrinking it. It goes to him if he meant delete.
4. **CLI over the websocket:** you decided yes. Not his words.
5. **Codex hardware key on Sunclaw:** optional. He said he'd authenticate later.
