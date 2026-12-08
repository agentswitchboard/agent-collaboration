# Harness · a steer needs a running turn · the pair

Commissioned by the Lead, claude-local session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b` (Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 25 November 2026, 22:02 EST.

| Role | Address | Model | Works in |
| --- | --- | --- | --- |
| Implementer | codex-local `01a21492-e789-7891-bd85-5a6896a8b06b` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.feat-harness-work-calls`, now on the new branch `feat/steer-needs-a-running-turn` from main `6f6e1684d` (the Lead switched it; the folder keeps its old name and its warm `target/`) |
| Verifier (duty: verification) | codex-local `01a21354-f3b3-7b62-b539-88d589422092` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration`, detached at main `6f6e1684d`; it fetches the Implementer's branch and checks out detached heads there |

- The plan: `2026-11-25-steer-needs-a-running-turn.md` beside this file. It governs. The owner's decision D48 it quotes wins over the plan where they differ.
- Send to each other with `agent-collaboration message send --endpoint codex-local --session <full id>`. Send to the Lead with `--endpoint claude-local --session 2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`. Use full session ids.
- **Implementer:** start now; do not wait for the Verifier's challenge. Keep an entries file at `tmp/2026-11-25-steer-needs-a-running-turn/entries-implementer.md` in your worktree: decisions with reasons, commands with counts and exit codes, stops. Push the branch and open a draft pull request when the first test is green. A stop goes to the Lead at once, with the lines. If your host refuses a command (a `git` write among them), tell the Lead what it refused; the Lead does it. Do not find another way round it.
- **Verifier, first:** challenge the plan's Tests section, and send the challenge to the Lead and the Implementer. Keep `tmp/2026-11-25-steer-needs-a-running-turn/entries-verifier.md` in your worktree. No live or staging run is part of this piece; do not start, stop or contact any Router.
- **Both: no new build folder.** Build only in your worktree's normal `target/`. No `CARGO_TARGET_DIR`, no second copy of the source. A wrong build is applied in place and restored. Nothing is run from `target/` unsigned.
- Same model lineage for both; no different-lineage seat is available. The independent review at the end is a third session, after the Verifier's final report and the Lead's acceptance.
