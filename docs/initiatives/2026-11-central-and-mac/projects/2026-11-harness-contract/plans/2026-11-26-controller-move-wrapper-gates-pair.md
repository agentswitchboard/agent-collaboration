# The controller leaves the Host · the three wrapper gates · the pair

Commissioned by the Lead, claude-local session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b` (Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 16:01 EST.

Step 1 is on main as `36626f6319f5f5346cf9cee0c20eea15c0a3135e` (pull request 454). The rest of the move is **not** seated: its plan was reviewed not ready (`../../../evidence/2026-11-26-controller-move/review-move-plan-steps-2-to-6.md`) and the Lead is deciding the cut. This is the one piece the reviewer cleared, its finding 8.

| Role | Address | Works in |
| --- | --- | --- |
| Implementer | codex-local `01a2154f-c77e-7c80-b8ac-d355663f2dfb` | `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli`, on the new branch `feat/harness-controller-wrapper-gates` from main `36626f631` |
| Verifier (duty: verification) | codex-local `01a2154f-daf8-7281-8b74-f7273bc5f588` | `/Users/shravansunder/code/projects/codex-router.verify-person-approvals-cli`, detached at main `36626f631` |

## The change, and nothing else

In `crates/acp-client-runtime`, three entries take the session task loop's types and are called only by ACP's own test fixture (`src/test_support/acp_owner_fixture_ports.rs:120, 355, 587`):

- `OwnerAcpWire::reapply_setting` and `OwnerAcpWire::enqueue_close` in `src/owner_wire.rs`;
- `OwnerStreamTarget::new`, with the `OwnerStreamCompletions` struct and its `EventPort` implementation, in `src/owner_wire/owner_session_stream.rs`.

Put those items, and every import and helper that exists only for them (the reviewer names the wrapper-related imports and carrier types), behind `#[cfg(feature = "test-support")]`. After the change ACP's product build names no item of `session_owner_task` outside the module itself and `lib.rs`. `session_owner_task.rs` does not move. No behaviour changes. No crate is created, no manifest edge is added or removed.

**Stop and tell the Lead if** any caller outside the fixture appears, if a product build needs one of the items, or if the gate needs a new feature or a manifest change.

## Proof

- **Implementer:** the crate and its consumers compile in each of these, with the command and exit code recorded: ACP default; ACP with `test-support`; ACP with `test-observation`; `acp-provider-adapters` normal and its tests; the Host default, the Host with `test-support`, and the Host's other feature compositions the repository's checks use. Then `git grep` showing where `session_owner_task` is still named in `crates/acp-client-runtime/src` and under which gate. Focused tests of the crate; clippy with warnings denied; format; the module-cycle check with no baseline change; the broad signed suite once on the final head. Entries in `tmp/2026-11-26-controller-move/entries-implementer.md`. Commit with `--no-gpg-sign` if signing fails twice; never `--no-verify`, never amend. Do not push.
- **Verifier:** before the build, name the wrong build (one of the three items left ungated) and say what observation fails for it: a build of ACP without `test-support` whose symbol list or `cargo check` with a deliberate `compile_error!` probe shows the item present; choose the observation and say why it can fail. After the build, observe it on the Implementer's head, and repeat the feature builds independently. Entries in `tmp/2026-11-26-controller-move/entries-verifier.md`. No Router is started or contacted.
- Build only in your worktree's own `target`. No `CARGO_TARGET_DIR`. Nothing is run from `target/` unsigned.
- Write to each other and to the Lead with `agent-collaboration message send`, full session ids. A stop goes to the Lead at once, with the lines.
