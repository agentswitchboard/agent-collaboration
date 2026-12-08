## WHAT I WAS BUILDING

Add direct message send and sender-scoped write status to MCP and the CLI so an agent can address a session on another Mac, get an outbox receipt, and check the write by request ID.

## STATE

- Worktree `/Users/shravansunder/code/projects/codex-router.feat-message-custody`. Branch `feat/message-send-and-status`. Tracked tree clean at `20d296988e928c0da02a06f6b558e256b3e22e0f`. Local commit, no tools PR.
- Tools base `a828714a5` merges main `bdab487a7` (#408) with the exact Central C7 types commit `f5f588a44`. Local `origin/main` was `cb82bc654` (#403). Neither the tools nor this C7 pin was in that main at handover. The Lead said Central lands C7 before tools. The earlier custody (#382), inbox retention (#385), all-pending outbox (#391), enrollment scope (#402), and enrollment store lifecycle (#407) work is already on main.
- Owner ordered a stop on new building. The Lead's last instructions allow already-running rechecks to finish. No wakes or schedules were set.

## WHAT WORKS, AND HOW I KNOW

All Rust runs used the worktree target, LLVM 22 and the configured signing runner for test executables.

| Check | Command and result |
| --- | --- |
| Tools through the application, loopback and Unix MCP, and compiled Unix CLI | `cargo nextest run --locked --offline -p collaboration-protocol -p collaboration-service -p collaboration-mcp -p agent-collaboration -p collaboration-client --build-jobs 4 --test-threads 4 --no-fail-fast --no-tests fail -E 'test(message_contract_keeps_exact_pair) \| test(named_v0_admission) \| test(message_routes_preserve) \| test(cli_send_and_status) \| test(success_schema_branches_match_main_golden_snapshot)'`. Five passed, exit 0. The message unit and the W1 directory answers were injected fixtures. |
| Negative control | Same package command and first four filters on one named wrong build. Four failed at the intended assertions, exit 100. Source restored byte-for-byte. |
| Final package partition | Same five packages and job counts with `-E 'not binary(e2e) and not (test(prompt_new_without_mode_is_refused_and_with_auto_works) or test(create_fast_flag_accepts_off_or_auto) or test(settings_set_fast_accepts_off_or_auto))'`. 634 passed, 13 skipped, exit 0. |
| Owned Host E2E | Built `cargo build --locked --offline -j 4 -p codex-router-debug-hosts --features runtime-test-support --bin board-debug-runtime`, signed it, and ran `TMPDIR=/private/tmp CODEX_ROUTER_E2E_HOST_BINARY="$PWD/target/debug/board-debug-runtime" cargo nextest run --locked --offline -p agent-collaboration --test e2e --build-jobs 4 --test-threads 4 --no-fail-fast --no-tests fail`. Three passed, exit 0. |
| Remaining Cursor fixture checks | `TMPDIR=/private/tmp cargo nextest run --locked --offline -p agent-collaboration --test integration --build-jobs 4 --test-threads 4 --no-fail-fast --no-tests fail -E 'test(provider_create_mode_cli)'`. One passed and three failed, exit 100. All three lose the fixture connection before ACP initialization. The precise cause is unverified. |
| Static gates | `cargo fmt --all -- --check` and `cargo clippy --locked --offline --workspace --all-targets -j 4 -- -D warnings` both exited 0. `cargo nextest run --locked --offline -p workspace-architecture-check --build-jobs 4 --test-threads 4 --no-tests fail -E 'test(collaboration_crate_layers_point_downward)'` passed one, exit 0. |
| Module cycles | `ARCHITECTURE_JOBS=2 cargo nextest run --locked --offline -p workspace-architecture-check --run-ignored only --build-jobs 4 --test-threads 4 --no-fail-fast --no-tests fail --success-output final`, unblessed. Running at checkpoint. |
| Staging or production | Not run. |

## WHAT IS NOT BUILT OR NOT VERIFIED

- The Host still needs the real message-unit port implementation, Fleet ID and W1 directory adapter. Until composition supplies these, the routes return `CouldNotStart`. The test port does not prove a message left the Mac.
- The approved D29 v0 seam uses a reported `callerSessionId` and exactly one local W1 match. The CLI reads the harness ID; MCP reports it explicitly. The service's private-field `AdmittedLocalSession` is the temporary stand-in. Swap it for the handover lane's custody type when available. The tools supply no proof argument, and the pinned custody code emits C7 `notYet`.
- No real per-session proof, start-machine integration, MCP/CLI launch credential, proved flush and replay, recipient inbox tool or handover, Host integration, or two-Mac observation was built or run here. The real proof prerequisites and unresolved credential, project, and replay custody decisions are in the session-proof note. The three Cursor fixture failures above remain open.

## WHAT I WOULD RIP OUT OR SIMPLIFY

- `crates/collaboration-protocol/src/message_tools.rs` repeats the send fields in `MessageSendArguments` and `MessageSendInput`. Keep caller context distinct from send fields, but give those fields one owner once the interface contract stabilizes. `crates/collaboration-mcp/src/mcp_server/message_tools.rs` then decodes those fields a second time to explain invalid input. Replace that error-classification pass with one checked decoder if it can preserve the current schema and exact address error.
- `crates/agent-collaboration/src/main.rs` and `crates/agent-collaboration/src/retired_command_groups.rs` both ask whether a leaf is an active message command. Give that decision to the CLI dispatcher once. Consider removing the test-era generic name `MessageBindings` in `crates/collaboration-service/src/collaboration_application/message_operations.rs`. It holds the admission owner, unit port and clock. Swap the admitted caller stand-in instead of keeping two identity types.
- `crates/switchboard-machine-enrollment-store/src/worker_lifecycle.rs` retains an `Arc::try_unwrap` failure arm and the corresponding `OwnershipUnconfirmed` variant at the reviewer's request. The review confirmation established that only two owners exist before the awaited Tokio task ends and one after. I would remove that extra state once the resource handoff is typed so the impossible path goes away. Keep the real `ReaperLost` and missing SQLite acknowledgement outcomes. That worker's Running/Exited/Reported sequence is an explicit enum checked through async code and tests. It does not use `state-machine-core`. The tools family adds no separate long-running lifecycle owner. I would put any further worker transitions in a checked machine.

## WHERE THINGS ARE

- Tools brief and ruling: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-message-tools/lead-rulings-step-zero.md`. Source map and original sketch: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-message-tools/step-zero.md`. Final build scope and raw receipt index: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-message-tools/handback.md`. Lane 1b design: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-message-tools/session-proof-step-zero.md`.
- Raw receipts: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-message-tools/` with `wrong-build.log`, `focused-restored.log`, `package-final.log`, `e2e-fixture-private-tmp.log`, `provider-fixture-private-tmp.log`, `clippy-final-green.log`, `fmt.log`, `layer-gate.log`, and `module-cycles.log`.
- Original staging briefs: `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-staging-path-briefs/common.md`, `lane-tools.md` and `lane-call-lane.md` in that directory. Earlier delivery and enrollment hand-backs: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-22-del-15b-message-custody/handback.md`, `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-inbox-expiry-and-retention/handback.md`, `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-outbox-all-pending-on-the-mark/handback.md`, `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-enrollment-one-organization/r2-handback.md` and `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-23-piece-ownership/r3-handback.md`.

## RESIDUE

The same worktree and its shared `/Users/shravansunder/code/projects/codex-router.feat-message-custody/target` remain. The target contains the signed `board-debug-runtime` fixture and is in use by the last scan. Receipts and documents are under the paths above. Wrong builds used the shared target and left no alternate target or export. Test temporary directories were fixture-managed. No owned Host, provider or Central process remains. The outstanding process at checkpoint is the unblessed module-cycle scan.
