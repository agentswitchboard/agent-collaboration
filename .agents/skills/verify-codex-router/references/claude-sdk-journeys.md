# Claude Native SDK journeys

**What a person can do:** run Claude Code through Switchboard's native Claude Agent SDK bridge (`ProviderTransport::LocalProtocol`) with fail-closed full-access reload (`T-0221` / `initiative/D236`), omitted-mode `auto` open/load/fork fallback (never falling back to asking `default`), truthful plan-mode model display (`T-0092`), saved model and effort reload (`T-0067` / `T-0158`), non-interrupting mid-turn steer (`priority: "next"`) and honest idle refusal (`D83` / `D88`), `D85` live image and PDF/text file attachments, `canUseTool` approvals and `AskUserQuestion`, `/btw` ephemeral side questions, M3 typed session items (`D107`), and full CLI-to-Host live turns through an enrolled isolated Host including large >3 KB approvals, cancel/recovery, queued delivery, background-agent follow-up prompts, steer-then-cancel isolation, Router MCP auto-allow, clean `SIGTERM` restart reload, and legacy `claude-agent-acp` settings / pre-M5b SQLite upgrade continuity.

**Adopted sources:** `2026-11-harness-contract/design.ts` (`R22`, `R26`, `R42`, `R44`; `V1`, `V4` Cases 6–7, `V9` Case 15, `V11`) and `initiative-decisions.ts` (`D40`, `D107`, `D190`, `D204`, `D236`).

## Prerequisites

- Signed debug binaries `target/debug/codex-router`, `target/debug/agent-collaboration`, `target/debug/authenticated-provider-debug-host` (`--features local-central-debug-host`), and `target/debug/examples/project_m3_examples` at the declared commit (`scripts/cargo_debug_signing_runner.sh --sign-only`).
- Installed `@anthropic-ai/claude-agent-sdk` `>= 0.3.341` (pinned in `verification/node_modules/@anthropic-ai/claude-agent-sdk` or supplied via `--sdk-path` / `SWITCHBOARD_CLAUDE_SDK_PATH`).
- Node.js `>= 22` and global `claude` CLI `>= 2.1.326` on `PATH` (for example `$HOME/.local/bin/claude`), signed in for cheap-model (`haiku`) live turns.
- Keep production `~/.codex-router`, shared `~/.codex-router-debug`, and ports `19741`/`19742` untouched. Every run creates owner-private (`0700`) temporary roots under `/tmp` and stops all owned child processes on exit.

## Running the bridge and doctor suite (`claude-sdk-live.ts`)

```sh
pnpm --dir verification install --frozen-lockfile
node verification/observations/providers/claude-sdk/claude-sdk-live.ts --help
node verification/observations/providers/claude-sdk/claude-sdk-live.ts \
  --mode all \
  --repo "$REPO" \
  --sdk-path "$REPO/verification/node_modules/@anthropic-ai/claude-agent-sdk" \
  --evidence "$EVIDENCE" \
  --export-m3 "$REPO/crates/claude-sdk-harness/tests/fixtures/claude_sdk_m3_examples.jsonl"
```

Modes:
- `doctor`: runs `codex-router doctor --router-root <temp> --json` with valid `SWITCHBOARD_CLAUDE_SDK_PATH` (`0.3.341`, Node `>= 22`, global `claude` resolved, `warning: null`) and an invalid path (actionable warning).
- `host-smoke`: starts an isolated `codex-router host --claude-sdk-path ...` on a free loopback port, verifies `agent-collaboration endpoints list` publishes `claude-local` as `available` over `transport: "localProtocol"` (`Claude Agent SDK` `0.3.341`), and confirms unauthenticated `conversation create` fails closed with `authenticationRequired` (`effect: "none"`).
- `bridge-live`: drives the compiled MIT bridge (`crates/claude-sdk-harness/src/claude_sdk_bridge.mjs`) directly against the pinned `@anthropic-ai/claude-agent-sdk` and real Claude Haiku across `initialize`, `T-0221` fail-closed `bypassPermissions` refusal and explicit `--mode default` override, live unapproved vs approved `bypassPermissions` elevation (`B6`), `V4` Case 6 command/skill separation and skill execution, `D85` live PNG image and PDF+text file attachments, `D83` idle steer refusal (`needsPrompt`), `canUseTool` deny and allow with real filesystem readback, real Rust `project_m3_examples` M3 export (`B8`), `steer` while awaiting approval (`waitsForAnswer`) and mid-turn non-interrupting steer (`priority: "next"` without cancelling the running foreground tool), `AskUserQuestion`, `T-0092` plan-mode model attribution, `/btw` ephemeral fork create/delete without prompts, turn interrupt and recovery, live `session/state_changed` observation (`B5`), `T-0067` reload across fresh bridge processes (both `default`+`haiku` and `plan`+`haiku` with history replay), and omitted-mode `auto` fallback on load and fork (never `default`).
- `all`: runs `doctor`, `host-smoke`, and `bridge-live` in order, writing `report.json`, `report.md`, and `bridge-live-notifications.jsonl` to `--evidence`.

## Running the enrolled isolated Host live suite (`claude-sdk-host-live.ts`)

```sh
node verification/observations/providers/claude-sdk/claude-sdk-host-live.ts --help
node verification/observations/providers/claude-sdk/claude-sdk-host-live.ts \
  --repo "$REPO" \
  --bin-dir "$BIN_DIR" \
  --sdk-path "$REPO/verification/node_modules/@anthropic-ai/claude-agent-sdk" \
  --evidence "$EVIDENCE"
```

Drives all 10 live Claude Haiku journeys (`j1`–`j10`) end-to-end through a real isolated enrolled `authenticated-provider-debug-host` (`--claude-sdk-path`), `codex-router`, and `agent-collaboration` CLI:
- `j1-create-prompt-session-read`: `conversation create --mode auto --model haiku`, live prompt with nonce, `session inspect`, and persisted M3 item readback in `<serviceDirectory>/session-log.sqlite`.
- `j2-b3-large-3kb-approval`: `--mode default` `Write` tool approval >3 KB (`approval list`, `approval read`, `approval decide --option 1`, file written >3,000 bytes).
- `j3-b4-cancel-then-prompt-no-reconcile`: mid-turn `conversation cancel` settles without `outcomeUnknown` and immediate follow-up `conversation prompt` succeeds without `operation reconcile`.
- `j4-b5-busy-delivery-queue`: `--delivery queue` submitted while turn 1 runs waits and completes cleanly without false orphan.
- `j5-b1-restart-and-reload`: clean `SIGTERM` stop (exit 0, `service.json` removed), `--resume-run-directory` restart, `conversation load`, and cross-restart nonce recall.
- `j6-router-mcp-tool-auto-allow`: Haiku invokes injected Switchboard Router MCP `endpoints_list` with zero human approval waits.
- `j7-b7-error-fidelity-unknown-session`: admission `notFound` and provider-layer `providerSessionNotFound` ("the provider no longer knows this session...") fidelity without generic `sdk_failure` or `outcomeUnknown`.
- `j8-r1-prompt-during-background-agent`: after Turn 1 spawns a background `Agent` (`run_in_background: true`, `sleep 12`), Turn 2 succeeds promptly without `TurnInProgress` or blocking on the background agent.
- `j9-r2-steer-then-cancel`: mid-turn `--delivery steer` cancelled via `conversation cancel` never executes (`should-never-run.txt` absent) and immediate recovery prompt succeeds without `busy`.
- `j10-upgrade-legacy-settings-and-prior-session`: exact live legacy `settings.jsonc` (`executable: "/usr/local/bin/claude-agent-acp"`, no `sdkPath`) qualifies cleanly in `codex-router doctor` and publishes `claude-local` `available` over `localProtocol` under `codex-router host --require-debug-isolation`; a Claude session whose SQLite row has pre-M5b `NULL` `requested_model` / `requested_effort` / `provider_resume_session_id` reloads cleanly across `--resume-run-directory` and remembers its prior turn.

## Validating exported M3 items

Validate every exported line of `claude_sdk_m3_examples.jsonl` via `cargo nextest run -p claude-sdk-harness m3_examples` (checks `crates/switchboard-session-payloads/contracts/Item.schema.json`, `x-maxUtf8Bytes`, exact round-trip, and Hub UUIDv7 IDs).

## Limits

- `claude-sdk-host-live.ts` verifies persisted M3 items in `<serviceDirectory>/session-log.sqlite` and `session inspect` rather than HTTP `session_read_page` (Hop 1 agent `Bearer` tokens are refused on `session_read_page` by design; full HTTP `session_read_page` / `session_read_follow` over a minted `SwitchboardTicket` is covered by `codex-router-host`'s `v10_session_read_serving::live_claude_haiku` suite).
- Permanent Rust suites (`cargo nextest run -p claude-sdk-harness`, `-p codex-router-host claude_sdk_test`, `-p switchboard-session-store`, `-p claude-account-adapter`) cover the controller/store/approval-custody seams, `V9` send-ledger races, `T-0160` 5s Keychain timeout, filled-store upgrade, and `sqlite-query-cost`.
