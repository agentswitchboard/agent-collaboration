# Claude Native SDK journeys

**What a person can do:** run Claude Code through Switchboard's native Claude Agent SDK bridge (`ProviderTransport::LocalProtocol`) with fail-closed full-access reload (`T-0221` / `initiative/D236`), omitted-mode `auto` open/load/fork fallback (never falling back to asking `default`), truthful plan-mode model display (`T-0092`), saved model and effort reload (`T-0067` / `T-0158`), non-interrupting mid-turn steer (`priority: "next"`) and honest idle refusal (`D83` / `D88`), `D85` live image and PDF/text file attachments, `canUseTool` approvals and `AskUserQuestion`, `/btw` ephemeral side questions, and M3 typed session items (`D107`).

**Adopted sources:** `2026-11-harness-contract/design.ts` (`R22`, `R26`, `R42`, `R44`; `V1`, `V4` Cases 6–7, `V9` Case 15, `V11`) and `initiative-decisions.ts` (`D40`, `D107`, `D190`, `D204`, `D236`).

## Prerequisites

- Signed debug binaries `target/debug/codex-router` and `target/debug/agent-collaboration` at the declared commit (`scripts/cargo_debug_signing_runner.sh --sign-only`).
- Installed `@anthropic-ai/claude-agent-sdk` `>= 0.3.341` (pinned in `verification/node_modules/@anthropic-ai/claude-agent-sdk` or supplied via `--sdk-path` / `SWITCHBOARD_CLAUDE_SDK_PATH`).
- Node.js `>= 22` and global `claude` CLI `>= 2.1.326` on `PATH` (for example `$HOME/.local/bin/claude`), signed in for cheap-model (`haiku`) live turns.
- Keep production `~/.codex-router`, shared `~/.codex-router-debug`, and ports `19741`/`19742` untouched. Every run creates owner-private (`0700`) temporary roots under `/tmp` and stops all owned child processes on exit.

## Running the script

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
- `bridge-live`: drives the compiled MIT bridge (`crates/claude-sdk-harness/src/claude_sdk_bridge.mjs`) directly against the pinned `@anthropic-ai/claude-agent-sdk` and real Claude Haiku across `initialize`, `T-0221` fail-closed `bypassPermissions` refusal and explicit `--mode default` override, `V4` Case 6 command/skill separation and skill execution, `D85` live PNG image and PDF+text file attachments, `D83` idle steer refusal (`needsPrompt`), `canUseTool` deny and allow with real filesystem readback, `steer` while awaiting approval (`waitsForAnswer`) and mid-turn non-interrupting steer (`priority: "next"` without cancelling the running foreground tool), `AskUserQuestion`, `T-0092` plan-mode model attribution, `/btw` ephemeral fork create/delete without prompts, turn interrupt and recovery, `T-0067` reload across fresh bridge processes (both `default`+`haiku` and `plan`+`haiku` with history replay), and omitted-mode `auto` fallback on load and fork (never `default`).
- `all`: runs `doctor`, `host-smoke`, and `bridge-live` in order, writing `report.json`, `report.md`, and `bridge-live-notifications.jsonl` to `--evidence`.

## Validating exported M3 items

Validate every exported line of `claude_sdk_m3_examples.jsonl` against `crates/switchboard-session-payloads/contracts/Item.schema.json` (or deserialized via `switchboard_session_payloads::Item`).

## Limits

- `host-smoke` exercises an unenrolled isolated debug Host and therefore stops at `authenticationRequired` on `conversation create`. Full CLI-to-Host live Haiku turns (including SQLite store persistence across Host restart and Hop 1 Router MCP auto-allow) require an enrolled debug/staging/preview Host with an admitted caller session and either a managed Claude profile (`--harness-accounts-v2`) or a dedicated non-shared proxy root; run [Sessions](feature-sessions.md), [Tools](feature-tools.md), and [Approvals](feature-approvals.md) against that target.
- Permanent Rust suites (`cargo nextest run -p claude-sdk-harness`, `-p codex-router-host claude_sdk_test`, `-p switchboard-session-store`, `-p claude-account-adapter`) cover the controller/store/approval-custody seams, `V9` send-ledger races, `T-0160` 5s Keychain timeout, filled-store upgrade, and `sqlite-query-cost`.
