# Switchboard Verification & Testing Standard

> **Purpose:** Governing verification standard across all Switchboard repositories (`codex-router`, `switchboard-public`, `agentswitchboard-tui`). Designed both as the canonical reference for Initiative Lead ↔ Milestone/Project Lead commissions and as the source document for a future reusable verification-design skill.
>
> **Adopted Philosophy:** Shift from trusting agent-authored example unit tests to **objective, invariant-driven proof across real boundaries** — thin unit tests where they belong, heavy property-based & deterministic simulation tests across state and network seams, real-browser and E2E property-based tests for UI and multi-process flows, and living `verify-<app>` skills maintained via `/sunstack-dev:practices-verification-maintenance`.

---

## 1. The Three Pillars & Why the Pyramid Has Changed

Our verification architecture rests on **three load-bearing pillars**:

1. **Common Skills & New Testing Pyramid (Instructions System):** Replace the old unit-test-heavy pyramid with a shared, cross-repo testing paradigm (this document → future common skill): thin surgical unit/Vitest Browser checks at the base, heavy **Hegel** property-based tests & **Turmoil** deterministic simulation in the middle, **Bombadil** UI E2E PBT & real multi-computer E2E at the top, and living `verify-<app>` cold-start scripts maintained via `/sunstack-dev:practices-verification-maintenance`.
2. **Repo-Specific `REVIEW.md` & `review-*` Skills (+ Future `@sunstack` SDK TS Rules):** Every repository (`codex-router`, `switchboard-public`, `agentswitchboard-tui`) pins a base-branch `REVIEW.md` and repo-specific `.agents/skills/review-<repo>/` rubric encoding its own boundaries, invariants, and 5-tier verification bar — later reinforced mechanically by `@sunstack` SDK TypeScript lint rules so reviewers check `origin/main`'s rubric rather than letting a PR grade itself.
3. **Verification Design Audited Across ALL Milestones — Including Prior Milestones:** Run `design-verification` review not only on upcoming milestones (M2 remaining, M3/M4, Staging) but **retroactively across prior shipped milestones** (M0/M1 Auth, Central Link, Prod Cutover) to close accumulated verification debt (`Machine login` / `Staging sign-in` `Open`, missing Turmoil reconnect/eviction/renewal simulations, missing Bombadil UI invariants, and `draft`/`never-run` rows in `verify-codex-router`).

### Why Example Unit Tests Alone Fail Autonomous Delivery

An AI agent writing both code and example-based unit tests encodes the same mental-model blind spots into both. A green unit suite proves only that the implementation matches the few inputs the author thought to write.

**Observed ground-truth lesson (2 Dec 2026):** `switchboard-public` had **3,557 passing unit tests** and **381 integration tests**, yet:
1. Production `switchboard-auth` killed both enrolled Macs (`Sunbook` and `Sunclaw`) via `refreshRefused` (`0s` clock-skew tolerance + `400 invalid_grant` on internal faults + non-atomic D1 rotation).
2. Even after the initial fix passed all `3,557` unit tests and `10/10` real `workerd + D1` host E2E tests, an independent cross-family Reviewer still caught two blocking bugs:
   - **F1 (High):** The `30s` replay window equaled `codex-router`'s `30s` `SIGN_IN_WAIT` HTTP timeout, so a stalled response retrying at `+31s` still wiped the refresh family.
   - **F2 (Medium):** A D1 read fault during request classification still returned `503 sign-in-unavailable`, which `codex-router` latches as a sticky in-memory fault until Router restart.

Both defects existed *in the boundary interaction between components over time and faults* — the exact class of bugs that example unit tests miss and that **property-based testing, deterministic network simulation, and cold-start E2E verification** catch.

---

## 2. When Is a Unit Test Required (and When Is It the Wrong Tool)?

Keep unit tests **thin, fast, and surgical**. Write a unit test ONLY when it owns a job that higher layers cannot prove cheaply or precisely; do NOT pad deliverables with dozens of mocked unit tests that restate implementation steps.

| Surface / Claim | Unit Test Required? | Required Verification Layer | Why |
| --- | --- | --- | --- |
| **Pure parser, codec, schema guard, error classifier** (`deny_unknown_fields`, malformed input refusal, wire error mapping) | **Yes (Core Unit)** | Core Unit + Pure PBT (`Hegel`) | Exact edge literals and error variants belong in tight deterministic unit tests, paired with generated fuzz/round-trip properties. |
| **Exact boundary math or threshold** (e.g. `now + 5` vs `now + 6`, TTL clamp `min`, backoff cap, fairness split arithmetic) | **Yes (Core Unit)** | Core Unit + Pure PBT (`Hegel`) | Off-by-one boundary pins are cheap and crystal clear as unit tests; properties prove monotonic/bounding invariants across all inputs. |
| **Isolated UI component DOM/a11y states** (disabled, loading, empty, long text, keyboard focus, ARIA roles) | **Yes (Vitest Browser)** | **Vitest Browser** (`@vitest/browser` + Playwright) | Test components in a real browser engine rather than mocked jsdom/happy-dom snapshots. |
| **Single deterministic bug regression witness** | **Yes (1 witness)** | Regression Unit + Property Test for the class | Pin the exact reproducer, then add a property or fault test so the entire failure class cannot recur. |
| **State machines & lifecycle reducers** (enrollment renewal, wake/schedule runs, outbox claims, session opening) | **No (not primary)** | **Pure Stateful PBT (`Hegel`)** | Hand-picked transition sequences miss interleavings; generated command sequences against a reference model find broken invariants automatically. |
| **DB/HTTP/Auth persistence & concurrency** (atomic D1 batch, clock skew, dropped responses, DB read faults) | **No** | **Integration PBT (`Hegel` on real SQLite / `workerd`+D1 / HTTP)** | Mocks hide transaction semantics, D1 non-atomicity, serialization errors, and real middleware wiring. |
| **Network, WebSocket, reconnect, eviction, QUIC, timeouts** | **No** | **Deterministic Network Simulation (`Turmoil`)** | Unit tests with fake channels cannot surface real timeout races, half-open drops, reordered frames, or reconnection resurrection bugs. |
| **Multi-step Web/Auth UI flows, navigation, back/reload races** | **No** | **E2E UI PBT (`Bombadil`) + Real Browser E2E** | Scripted happy paths miss stuck spinners, broken redirects, console errors, and illegal state transitions under arbitrary user paths. |
| **Cold-start operability of a built/deployed app** (boot, readiness, health check, real user/CLI journey, cleanup) | **No** | **Living `verify-<app>` Skill + Self-Describing Scripts** | Tests inside a harness do not prove an agent or operator can start the real binary/worker cold and complete the user journey. |

---

## 3. The Five-Tier Verification Model (Mandatory for Every Lead)

Every Project or Milestone Lead MUST design and declare all five tiers in each deliverable's design/verification plan **before** implementation begins. If a tier genuinely does not apply to a deliverable (for example, a pure backend change has no browser UI), mark it **`N/A`** with one concrete sentence explaining why — never omit it silently.

| Tier | Name | Rust Stack (`codex-router`) | TypeScript / Web Stack (`switchboard-public`, `agentswitchboard-tui`) | What It Proves |
| --- | --- | --- | --- | --- |
| **Tier 1** | **Core Component Unit Tests** | `cargo test` / `cargo nextest` (thin pure tests) | `vitest` (pure logic) + **`@vitest/browser`** (UI components in real browser) | Exact parser/schema refusals, boundary off-by-ones, error classifications, and real-DOM component states. |
| **Tier 2** | **Pure Property-Based Tests (PBT)** | **`hegel`** (Rust stateful models & generators + shared `central_engine_test_support::reach::ReachTracker` from PR `#535`; `hegel-review H1–H12`) | **`@hegeldev/hegel`** + `createReachTracker` + `hegel-review H1–H12` (pure model & codec invariants) | Invariants hold across hundreds of generated inputs and state-machine command sequences with post-assertion reach tracking, deterministic pins outside Hegel loops, exact refusals, and multi-seed `HEGEL_SEED` verification. |
| **Tier 3** | **Integration PBT & Network Simulation** | **`hegel` over real SQLite / Tokio** + **`turmoil`** (deterministic network/clock/fault sim) | **`@hegeldev/hegel` over real `workerd`+D1 & Node+SQLite** with fault/skew injection | Real persistence, atomicity, client↔server timeout interaction, eviction/reconnect recovery, and concurrency races. |
| **Tier 4** | **Real-Entry E2E & E2E PBT** | Real multi-process / two-Mac (`Sunbook` ↔ `Sunclaw`) & staging E2E + randomized E2E scenario sequences | **Antithesis `Bombadil`** (temporal-logic UI property explorer) + Playwright real-host journeys | Real deployed/built apps obey user-facing invariants under arbitrary interaction paths, reloads, restarts, and failures. |
| **Tier 5** | **Living `verify-<app>` Skill & Scripts** | `.agents/skills/verify-codex-router/` + self-describing scripts in `verification/` | `.agents/skills/verify-auth/` (`scripts/verify-auth/`), `.agents/skills/verify-tui/` (new) | Any agent can run the recipe cold against the real target, verify readiness/health, drive the journey, capture evidence, and clean up. |

---

## 4. Tooling Ground Truth Across Our Repositories (as of 7 Dec 2026)

Keep current repo reality distinct from target state:

| Repository | App / Surface | Current Reality (Verified from Source, 2026-12-07) | Gaps to Close |
| --- | --- | --- | --- |
| **`codex-router`** | Mac Host, CLI, MCP, Tokio Central, CF Central Worker | **Hardening Track Shipped (`#535`, `#540`, `#541`):** base-branch `REVIEW.md`, thin `AUTOMATIONS.md`, actionable `AGENTS.md` pointers, shared Rust `ReachTracker` (`crates/central-engine-test-support/src/reach.rs`, `hegel-review H1–H12`), TUI frame-observer `16 -> 5` child-launch speedup (`#541`), and `.agents/skills/verify-codex-router/`. | Add **`turmoil`** deterministic link/reconnect/renewal/wake harness; bind lasting M3/M4 & M5a–M5c journeys into `verify-codex-router`; land archived **Router PR 2c Option B** (4-endpoint cheap-model live harness smoke inside `codex-router-host` `[dev-dependencies]`) after M2 `D119` (`PR #542`). |
| **`switchboard-public`** | Sign-in Worker (`workerd`+D1), Node Sign-in Host, Auth/Approvals Web UI | **Hardening Track Shipped (`#68`, `#71`, `#73`, `#74`, `#75`):** base-branch `REVIEW.md`, thin `AUTOMATIONS.md`, actionable `AGENTS.md` pointers, `createReachTracker` + `hegel-review H1–H12`, focused PR `E2E (node parity)` + nightly 3-shard Node parity workflow (`#74`), and closed `Machine login` + `People CLI` journeys in `.agents/skills/verify-auth/`. | Wire **`@vitest/browser`** for UI components and **Bombadil** temporal-invariant UI PBT where applicable; keep `verify-auth` journeys current across M2c/P1 UI updates. |
| **`agentswitchboard-tui`** | OpenCode TUI, Local Gateway, Daemon QUIC Shim | Effect Schema + OpenCode core; **zero repo verification/review/CI scaffolding** (`AGENTS.md`, `REVIEW.md`, `AUTOMATIONS.md`, `.agents/skills/verify-tui/`, `.agents/skills/review-tui/`, `.claude/skills/` symlinks, and `.github/workflows/` are all missing — verified 2026-12-07). | **M3 Gate:** Bootstrap pure rules/skills/CI scaffolding PR first (`AGENTS.md`, base-branch `REVIEW.md`, `AUTOMATIONS.md`, `.agents/skills/{verify-tui,review-tui}/`, `.claude/skills/` symlinks, `.github/workflows/`), then bind M3/M4 lasting journeys (`V1, V2, V10–V19, V32, V33, V38`) and `ReachTracker`/H1–H12 + `turmoil` checks. |

---

## 5. Maintaining `verify-<app>` Skills & Scripts (`/sunstack-dev:practices-verification-maintenance`)

Every app maintains **one** canonical verification recipe under `.agents/skills/verify-<app>/`, with `.claude/skills/verify-<app>` as a relative symlink (`../../.agents/skills/verify-<app>`), and **one self-describing script per lasting journey** in the repo's scripts directory:

```text
<repo>/.agents/skills/verify-<app>/
  SKILL.md        # app identity, launch & readiness signal, read-only health check, journey index, evidence, cleanup
  references/     # one file per journey (or small group) + rare setup notes
<repo>/.claude/skills/verify-<app>  ->  ../../.agents/skills/verify-<app>
<repo>/<scripts-dir>/               # one self-describing script per journey (never copied into SKILL.md)
```

### Non-Negotiable Rules for `verify-<app>`
1. **Expected outcomes come ONLY from the adopted source** (spec, contract, owner decision) — never copied from what the app currently outputs (`principle-write-tests-that-can-fail`). Rewriting a journey to match a regression turns a bug into a permanent passing check.
2. **Every script is self-describing and runnable cold:** clear header + `--help` stating what it proves, its inputs, readiness check, evidence output path, and owned cleanup.
3. **No deliverable closes with an `Open` or `draft` journey:** before a deliverable is accepted, the paired 🔬 Verifier maintains the journey via `practices-verification-maintenance` and drives it cold against the real target.
4. **Never store credentials, past run logs, or script copies inside `SKILL.md`.**
5. **Never bypass anti-bot/CAPTCHA gates:** real Turnstile/OAuth interactive steps use explicit owner checklists or adopted staging-only configuration locks (such as `a03`'s `*.workers.dev`-locked staging verification entry), never bypasses.

---

## 6. Pillar 2 & Pillar 3: Repo Rubrics (`REVIEW.md` / `review-*`) & All-Milestone Verification Audit

Verification collapses if the implementing agent can quietly grade its own homework or leave prior milestones unverified.

### Pillar 2 — Repo-Specific `REVIEW.md`, `AUTOMATIONS.md`, `review-*` Skills, and Pure PR Splits
1. **Base-Branch `REVIEW.md`, Thin `AUTOMATIONS.md`, and Actionable `AGENTS.md` Pointers:** Each repository (`codex-router`, `switchboard-public`, `agentswitchboard-tui`) pins a canonical `REVIEW.md` on `main` (reviewers always read from `origin/main`), a thin `AUTOMATIONS.md` cataloging recurring workflows/checks, and an actionable `AGENTS.md` with concise pointers to `REVIEW.md`, `AUTOMATIONS.md`, and `.agents/skills/*`.
2. **Pure Rule/Skill/Docs vs. Product-Code PR Splits:** Keep repository rules, skills, automation configs, and documentation PRs cleanly separated from product code and test PRs so independent reviewers never face mixed-change rubric edits alongside code under review.
3. **Repo-Specific `review-*` Skills & Future `@sunstack` SDK TS Rules:** Pair `REVIEW.md` with `.agents/skills/review-<repo>/` (e.g., `review-codex-router`, `review-switchboard`, `review-tui`) holding repo-specific fault probes, mutation procedures, and forbidden shortcut patterns; promote repeatable structural checks into deterministic `@sunstack` SDK TypeScript rules.
4. **Hegel `ReachTracker` + `hegel-review H1–H12` Quality Gate:** Every stateful or multi-branch PBT uses campaign-scoped `hegel::Hegel::new` with `central_engine_test_support::reach::ReachTracker` (Rust) or `createReachTracker` (TS), marks reach strictly **after** assertions pass, keeps deterministic edge pins outside the Hegel loop, asserts exact refusal variants/codes, and proves multi-seed stability (`HEGEL_SEED`).
5. **Cross-Family Separation & Mutation Sensitivity:**
   - **🔬 Verifier** runs as a separate Sidekick with `Verifier lineage != Implementer lineage` (unless explicitly covered by a documented `ownerWaiver`).
   - **🔎 Independent Reviewer** runs as a fresh zero-authoring-history Sidekick with `Reviewer lineage != Implementer lineage`.
   - Every planned check states an explicit **wrong-build falsifier** (`principle-write-tests-that-can-fail`), and every verification design check declares `lasting` vs `temporary` journey lifetime plus concrete test targets (`design-verification`). For high-risk invariants (atomicity, auth refusal, race convergence, classification guards), prove at least one key test **actually fails** when the guard is mutated in isolated scratch.
   - **3-Round Repair Circuit Breaker:** Three failed repair rounds on the same defect class halt auto-patching and escalate the mental-model break to Lead and Owner.

### Pillar 3 — Verification Design Audit Across ALL Milestones (Current, Prior & Future M5a–M7)
Every milestone — **including shipped prior milestones and future M5a–M7 milestones** — must have an audited, reviewed Verification Design covering all five tiers:

| Milestone Scope | Verification Design Audit & Uplift Requirement |
| --- | --- |
| **Prior Milestones (M0 / M1 / Auth / Central Link)** | **Closed (2026-12-07):** `REVIEW.md`, `AUTOMATIONS.md`, actionable `AGENTS.md` pointers on both `codex-router` & `switchboard-public`; Switchboard `verify-auth` `Machine login` + `People CLI` + PR/nightly Node parity (`#68/#71/#73/#74/#75`); Router `ReachTracker` (`#535`) + TUI frame-observer speedup (`#541`). **Remaining:** add `turmoil` deterministic WebSocket eviction/reconnect + `SIGN_IN_WAIT` renewal timeout simulation in `codex-router`. |
| **Active Staging (`a02` Sunclaw + `a03` Cloudflare)** | P6 intermediate `a02`+`a03` staging pass completed (`v0.1.192 @ 52b3c0a39 + Switchboard main @ 87334a20b5`); continue promoting lasting cold-start staging journeys into `verify-codex-router` / `verify-auth`. |
| **Active M2 / M2b / M2c** | Enforce `ReachTracker`/H1–H12 on wake/approval/governance state machines (`approvals/DEL-16`, `wakes/DEL-03`); maintain Switchboard `verify-auth` all-pages perf + Chromium host E2E + screenshot verdicts. |
| **Active M3 / M4 (`session-stream`, `daemon-gateway-tui`, `agentswitchboard-tui`)** | **Mandatory M3 Gates (Audited 2026-12-07):** (1) Bootstrap `agentswitchboard-tui` repo scaffolding first in a clean rules/skills/CI PR (`AGENTS.md`, base-branch `REVIEW.md`, `AUTOMATIONS.md`, `.agents/skills/{verify-tui,review-tui}/`, `.claude/skills/` symlinks, `.github/workflows/`); (2) bind Tier 5 lasting journeys (`V1, V2, V10–V19, V32, V33, V38`) into `.agents/skills/verify-tui/` & `.agents/skills/verify-codex-router/`, add `lasting`/`temporary` lifetimes to `session-stream` `V12–V15`, and name concrete test targets on `daemon-gateway-tui` `V5`/`V6`; (3) require `ReachTracker` + `hegel-review H1–H12` on `V22`, `V30`, `V5`, `V16`; (4) add explicit wrong-build falsifiers on `session-stream` `V11–V15` and `daemon-gateway-tui` `V2`; (5) split pure rules/skills/docs PRs cleanly from product code PRs. |
| **Upcoming M5a–M5c (`harness-contract`)** | Add `ReachTracker`/H1–H12 + `verify-codex-router` bindings to `projects/2026-11-harness-contract/design.ts` before build, and absorb archived **Router PR 2c Option B** (4-endpoint cheap-model live harness smoke inside `codex-router-host` `[dev-dependencies]`, archived in `tmp/receipts/verification-review-retire/`) right after M2 `D119` (`PR #542`) merges. |
| **Upcoming M5d / M5e / M7 (`iphone-client`)** | Require full, reviewed 5-tier Verification Designs (Tier 1–5 + `ReachTracker`/H1–H12 + `verify-<app>` bindings + explicit wrong-build falsifiers) **before** commissioning any build (`projects/2026-11-iphone-client/design.ts` is currently a 14-line stub with `0` checks). |

---

## 7. Lead Commission Checklist (Reference Block for All Lead Comms)

Every Project or Milestone Lead attaches this 5-tier verification contract to each deliverable design and handback:

- [ ] **Tier 1 (Core Unit / Vitest Browser):** Only thin pure edge/parser/boundary unit tests + real-browser UI component tests (no redundant mocked unit padding).
- [ ] **Tier 2 (Pure PBT — `Hegel` + `ReachTracker` + H1–H12):** State machines, codecs, policies, and schedulers proved with campaign-scoped `hegel::Hegel::new`, post-assertion `ReachTracker`/`createReachTracker` reach marks, deterministic pins outside Hegel loops, exact refusals, and multi-seed `HEGEL_SEED` verification.
- [ ] **Tier 3 (Integration PBT / `Turmoil`):** Real persistence (`SQLite` / `workerd`+D1) + fault/clock-skew/timeout/reconnect simulation covering cross-boundary failure modes.
- [ ] **Tier 4 (Real-Entry E2E & E2E PBT):** Real built/deployed target exercised end-to-end; UI surfaces include **Bombadil** temporal invariants; multi-machine features include real two-Mac / staging proofs.
- [ ] **Tier 5 (`verify-<app>` Maintenance):** Canonical `.agents/skills/verify-<app>/` + self-describing journey script updated via `/sunstack-dev:practices-verification-maintenance` and driven cold against the real target (zero `Open`/`draft` rows for shipped scope; every check declares `lasting`/`temporary` + concrete test target + wrong-build falsifier).
- [ ] **Honest Independence & Pure PR Splits:** Cross-family Verifier + fresh Independent Reviewer checking against base-branch `REVIEW.md`, with mutation sensitivity verified on load-bearing guards and rules/skills/docs PRs kept cleanly separated from product code PRs.
