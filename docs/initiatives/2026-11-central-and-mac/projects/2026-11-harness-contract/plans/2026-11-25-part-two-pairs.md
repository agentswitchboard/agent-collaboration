# Harness part two · the two pairs

Commissioned by the Lead, claude-local session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b` (Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 25 November 2026, 22:14 EST.

| Track | Role | Address | Model | Works in |
| --- | --- | --- | --- | --- |
| A, session lifecycle | Implementer | codex-local `01a2154f-c77e-7c80-b8ac-d355663f2dfb` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli`, now on the new branch `feat/harness-lifecycle-contract` from main `6f6e1684d` (the Lead switched it; the folder keeps its old name) |
| A | Verifier (duty: verification) | codex-local `01a2154f-daf8-7281-8b74-f7273bc5f588` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.verify-person-approvals-cli`, detached at main `6f6e1684d` |
| B, requests, owner hand-back, harness gone | Implementer | codex-local `01a21564-a347-7f50-bca7-fab3d1d79716` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.feat-central-signed-approvals-removed`, now on the new branch `feat/harness-requests-contract` from main `6f6e1684d` (the Lead switched it; the folder keeps its old name) |
| B | Verifier (duty: verification) | codex-local `01a21564-b12f-7d22-a22d-1b6a3d6df3b9` | OpenAI Sol, high | `/Users/shravansunder/code/projects/codex-router.verify-central-signed-approvals-removed`, detached at main `6f6e1684d` |

- The plan: `2026-11-25-part-two-the-rest-of-the-contract.md` beside this file. It governs. Its governing sources win over it where they differ. Your track is the column of its table "Two tracks, two pairs".
- **Tonight you do step 0 only: the types.** Report to the Lead and stop. Do not edit `acp-client-runtime` or `codex-router-host` before the Lead answers.
- The trial to start from: `git show e48da7352:crates/switchboard-harness-contracts/src/harness_provider.rs` and `attachment_contract.rs`, `dispatch_contract.rs` beside it. It is read and completed, not merged.
- Send to each other with `agent-collaboration message send --endpoint codex-local --session <full id>`. Send to the Lead with `--endpoint claude-local --session 2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`. Use full session ids. The two Implementers may write to each other about the shared shapes of decision 3 (the generic payloads): agree one form, and tell the Lead which.
- **Implementers:** keep an entries file at `tmp/2026-11-25-harness-part-two/entries-implementer.md` in your worktree: decisions with reasons, the step 0 table the plan asks for, commands with counts and exit codes, stops. A stop goes to the Lead at once, with the lines. If your host refuses a command (a `git` write among them), tell the Lead the files and the commit message; the Lead reads the change and commits it. Do not find another way round it.
- **Verifiers:** during step 0, hunt for what the declared types cannot express, as the plan says, from the inventory and the code. Keep `tmp/2026-11-25-harness-part-two/entries-verifier.md` in your worktree. Send findings to your Implementer and the Lead. No live or staging run is part of this piece; do not start, stop or contact any Router.
- **Build folder:** your worktree's `target/debug` is a copy-on-write clone of a fully built folder (Track A's Implementer has the original). Build only there. No `CARGO_TARGET_DIR`, no second copy of the source. Nothing is run from `target/` unsigned.
- Same model lineage for all four; no different-lineage seat is available. The independent review at the end is a separate session.
