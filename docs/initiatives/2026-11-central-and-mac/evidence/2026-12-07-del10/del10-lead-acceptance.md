# 🦁 Lead Five-Condition Acceptance — `messages/DEL-10` (`1daa9a508`)

- **Target:** `1daa9a508` (`feat/messages-del10-push-handover`, base `origin/main` `6b2c57110`, on top of `0185c4c65`)
- **Worktree:** `/Users/shravansunder/code/projects/codex-router.feat-messages-del10-push-handover`
- **Design Authority:** `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/commissions/2026-12-06-messages-del10-claude-peer-handover-design.md` & `tmp/del10-implementer-brief.md`
- **Owner Decisions:** `2026-12-06 18:08–18:10 EST` — BOTH `MessageDelivery::Auto` and `MessageDelivery::Steer` push-deliver via `ClaudeCodePeerSocket::write_user_message` for live interactive Claude Code TUI sessions, AND normal Codex app-server (`CodexAppServerDeliveryRoute` / `NativeControlBackend`) is included in the same 3-way composite handover port.
- **Status:** **RE-ACCEPTED FOR REMEDIATION RE-REVIEW AT `1daa9a508`** (Reviewer Findings 1–3 closed & verified; raw Host & sensitivity receipts saved; version bump & `origin/main` `2c897f45d` merge queued right after Reviewer sign-off).

## Remediation Update (`0185c4c65..1daa9a508`)

- **Finding 1 closed (Codex `turn/steer` refusal):** `codex_app_server_notice_delivery.rs` maps both typed `nativeFailure` values (`turn/steer` `nativeRejected` and `thread/turns/list` `missingActiveTurn`) to `Refused(MessageRefusal::CannotSteer)` on explicit `Steer` wakes and `DefinitelyNotWritten(CannotSteer)` on notices, while keeping `Auto` wakes deferrable, `nativeRequestUnavailable` retryable, and malformed/lost steer receipts `WakeHandoverUncertain`. Proved with 3 new real-socket `collaboration-service` integration tests (**16/16** PASS) + adapter + composite tests.
- **Finding 2 closed (Real live managed ACP owner overlap):** `managed_owner_test_support.rs` (123 lines) drives a real live managed ACP owner in `Busy` (`Running`) and `Cancelling` states through real `ManagedAcpNoticeAdapter` and `ManagedAcpWakeAdapter` against a writable same-ID Claude peer registry record, asserting exact ACP outcomes and zero Codex/Claude downstream calls/writes.
- **Finding 3 closed (Behavioral red/restore mutation receipts):** All 3 targeted guard mutations (M1 Codex steer refusal, M2 real managed ACP overlap precedence, M3 generation guard & uncertain wake suppress-replay) failed red on exact targeted assertions and restored cleanly (`git diff --exit-code` 0), recorded in `tmp/del10-sensitivity-receipts.md`.
- **Exact-Head Proof at `1daa9a508`:**
  - **🔬 Independent Sol Verifier (`01a2502d`, `tmp/del10-verifier-report.md:86`):** fmt exit 0, Clippy `--all-targets -- -D warnings` exit 0, **16/16** real-socket `collaboration-service` integration tests PASS, **54/55** Host `delivery` tests PASS (sole failure was sandbox `SUN_LEN` under `TMPDIR="$PWD/tmp"`), all 8 changed `.rs` files `<= 489` lines, all 3 mutation receipts inspected and restored behavior verified.
  - **🦁 Unsandboxed Lead Controls at `1daa9a508`:** `cargo nextest run -p codex-router-host --lib delivery` (**55/55** PASS) + `collaboration_runtime` (**40/40** PASS, including `shipping_host_wake_from_persisted_session_reaches_seen` after `pnpm --dir verification install --frozen-lockfile`), raw log at `tmp/del10-lead-host-nextest.log`.
  - **Open boundaries:** Live isolated debug Host delivery to a real Codex app-server & real Claude terminal, `waiting for approval` ACP state (not reachable via plain-prompts `RestoreRig`), and `review-checks.ts` (`@sunstack/sdk` not installed in worktree) remain explicitly named open boundaries prior to PR/CI.

## Verified Sidekick Provenance

| Seat | Endpoint | Session ID | Model | Effort | Lineage | Role & Basis |
|---|---|---|---|---|---|---|
| 🦁 Lead | `antigravity-local` | `b3e98084-7399-4b93-b2d6-d99678ca474a` | Gemini (owner-chosen) | high | Gemini | Authored `complete-design` brief & Lead acceptance after inspecting source, Verifier report, and unsandboxed test controls |
| 🐒 Implementer | `claude-local` | `9b9ecdbe-8a5a-41e5-837a-78b9c2bf3e30` | `opus` | — (`claude-local` omits `--effort`) | Claude | Authored `0185c4c65` (19 files, +2493/-204) |
| 🔬 Independent Verifier | `codex-local` | `01a2502d-bb75-70c1-a787-fcdaf0e3685c` | `gpt-6.2-sol` | `high` | OpenAI (`!= Claude`) | Independently verified `0185c4c65` (`tmp/del10-verifier-report.md`) |
| 🔎 Fresh Independent Reviewer | `codex-local` | *(fresh session to be assigned)* | `gpt-6.2-sol` | `high` | OpenAI (`!= Claude` & `!= Gemini`) | Independent delivery review |

## Five-Condition Acceptance

1. **All requirements met:**
   - 3-way `CompositeManagedNoticePort` (`crates/codex-router-host/src/composite_notice_delivery.rs`, 64 lines) and `CompositeWakeDeliveryPort` (`crates/codex-router-host/src/composite_wake_delivery.rs`, 115 lines) enforce strict precedence: `Managed ACP -> Codex App-Server -> Claude Code Peer`.
   - `CodexAppServerDeliveryRoute::deliver_host_text` (`crates/collaboration-runtime/src/codex_app_server_delivery_route.rs`, 487 lines) reuses `deliver_native` without altering the Layer-0 `SessionDeliveryRoute::deliver` router-link contract.
   - `CodexAppServerNoticeAdapter` / `CodexAppServerWakeAdapter` (`codex_app_server_notice_delivery.rs`, 326 lines) and `ClaudePeerNoticeAdapter` / `ClaudePeerWakeAdapter` (`claude_peer_notice_delivery.rs`, 232 lines) preserve `Unknown -> NotKnown(WriterOutcomeLost)` / `WakeHandoverUncertain` suppress-replay semantics, `generation_guard` once-at-top enforcement, and `Auto` + `Steer` push-delivery on Claude peer socket (`Queue` defers).
   - `message_startup.rs` (542 lines) and `startup_composition.rs` (562 lines) wire both composite ports unconditionally (outside `if let Some(supervisor) = &inventories.provider_supervisor`), keeping `approval_notice_delivery` and `remote_create_executor` supervisor-gated.
   - Zero Central, migration, or `switchboard-message-custody` trait changes.

2. **Tests pass (Independent Verifier + Unsandboxed Lead Controls):**
   - **🔬 Independent Verifier (`01a2502d`, `tmp/del10-verifier-report.md`):**
     - `cargo fmt --check`: exit 0
     - `cargo clippy -p collaboration-runtime -p codex-router-host -p collaboration-service --all-targets -- -D warnings`: exit 0
     - `cargo nextest run -p collaboration-service --test integration message_delivery_paths`: **13 passed / 13**, exit 0 (4 new real-socket `deliver_host_text` cases: `turn/start`, `turn/steer`, idle explicit-Steer refusal, disconnect `OutcomeUnknown`)
     - `cargo nextest run -p workspace-architecture-check`: **131 passed / 131** (1 ignored cargo-modules), exit 0
     - Focused `codex-router-host --lib` suite: **32/33 passed**; the 1 failure (`managed_claude_takes_precedence_over_the_same_id_in_the_terminal`) was solely the Codex `workspaceWrite` sandbox blocking `/bin/ps`, and `collaboration-runtime --lib` hit macOS `SUN_LEN` under `TMPDIR="$PWD/tmp"`.
   - **🦁 Unsandboxed Lead Controls at `0185c4c65`:**
     - `env -u CC -u CXX cargo nextest run -p codex-router-host --lib managed_claude_takes_precedence`: **PASS**, exit 0.
     - `env -u CC -u CXX cargo nextest run -p collaboration-runtime --lib`: **PASS**, exit 0 (entire 266-test lib suite green).
   - **🐒 Implementer (`9b9ecdbe`) also ran:** `cargo nextest run -p codex-router-host joined_`: **65 passed / 65**.

3. **Code quality & file-size checks pass:**
   - Every touched `.rs` file is `<= 562` lines (strictly `<= 600` lines; verified by Verifier `wc -l` table in `tmp/del10-verifier-report.md:62-82`).
   - `git diff --check origin/main..0185c4c65`: exit 0; clean tracked working tree.

4. **Lead Decisions Recorded on Verifier Proof-Challenge Observations:**
   - **Loading/closing ACP session fallthrough:** Matches the brief — `ManagedAcpNoticeAdapter` returns `NotOpen` and `ManagedAcpWakeAdapter` returns `NotMine` for non-`Live` snapshots.
   - **Pre-write `while_live` check:** Codex and Claude notice adapters check `notice.target()`, `notice.can_take_at()`, and `notice.while_live()` synchronously right before the async write (since `ClaimedNotice::while_live` forbids async work inside its closure); outer custody deadline/stop still settles uncertain races as `NotKnown`.
   - **Pre-existing `collaboration_runtime` startup test failures:** Implementer confirmed the 3 `shipping_host_*` setup panics ("external provider binding was not found") reproduce identically on parent `6b2c57110` (unrelated to DEL-10).

5. **Explicit Unverified Boundaries & Merge Risk:**
   - **Live debug Host proof:** Has not yet been run against a live isolated debug Host with a real Codex app-server session and a real interactive Claude Code TUI session receiving Central DMs and `Steer` wakes.
   - **Adapter-to-real-Codex-route seam:** `CodexAppServerDeliveryRoute::deliver_host_text` is proved on real sockets in `collaboration-service`, and `CodexAppServerNoticeAdapter`/`WakeAdapter` are proved against a scripted `CodexHostTextRoute`; no single test combines custody -> Host adapter -> real native socket end-to-end.
   - **Version bump & `Cargo.lock` (`serde_json 1.0.157`):** Intentionally deferred until PR `#530` merges to `main`.
   - **Worst-case merge risk:** Subtle discrepancy in outcome mapping between real `CodexAppServerDeliveryRoute::deliver_host_text` and `CodexAppServerNoticeAdapter` (e.g. a real native refusal variant mapping to `Unknown` instead of `Deferred` or vice versa), or a `Loading` ACP Claude session briefly falling through to a writable `~/.claude/sessions` socket. Mitigated by exhaustive match arms (`#![deny(clippy::wildcard_enum_match_arm)]`) and `collaboration-service` real-socket tests.
