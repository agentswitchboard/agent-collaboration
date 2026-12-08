# Harness project · A steer with no running turn is refused (D48)

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:02 EST. Base: product main `6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab` (0.1.163).

## The decision this builds

Owner, 25 November 2026, decision D48: a steer sent to a session with no turn running is refused with "no running turn; send a prompt, or use auto". His earlier words on the same choice: "tell the caller, it's invalid, why, what the right state transitions are". His question "auto is send or steer, right?" is answered yes: auto sends a prompt when the session is idle and steers when a turn is running. Auto does not change.

"Explicit steer" below means the caller asked for steer by name. "Auto" means the caller left the choice to the Router.

## What the code does today (read by the Lead on main)

| Where | What it does today |
| --- | --- |
| `crates/provider-session-machines/src/session_owner/owner_reducer/input_effects.rs:785-790`, `admit_steer` | When the session is idle it calls `admit_prompt(input, PromptAdmission::Direct)`: an explicit steer to an idle session **starts a turn** |
| Who reaches that branch | `SessionOwnerCommand::Steer`, built for the prompt tool's `delivery: steer` at `crates/codex-router-host/src/external_provider_supervisor/provider_owner_prompt.rs:272`; and `PlaceDelivery` with `DeliveryInput::Steer` for a message delivered with steer (`owner_reducer/delivery_evidence_effects.rs:38-52`, from `provider_owner_delivery.rs:350`) |
| Auto, same file `:88-100`, `admit_prompt_on_run` | Chooses steer only inside `if let SessionTurn::Running`. An idle auto input is a prompt. It never reaches `admit_steer`'s idle branch |
| The turn ends after the steer is accepted, before its saved mark returns: `input_effects.rs:845-866`, `steer_marked` | Undoes the mark and answers "input unsent" |
| The turn ends after the steer is handed to the harness | The Host chooses the idle policy at `crates/codex-router-host/src/session_owner_execution.rs:403-407`: `Refuse` only for a notice, `AllowOwnerPrompt` for every other steer. ACP answers "promptRequired"; `crates/acp-client-runtime/src/owner_wire.rs:714-730` turns that into `DispatchResult::PromptRequired`; the machine keeps a `steer_replacement` (`dispatch_effects.rs:314-327`) and re-admits it as a queued prompt (`input_effects.rs:398-403`). **Explicit and auto take the same path**: `AuthorizedWork::Steer(input)` does not say which it was |
| The Codex-native message route | Already refuses: `crates/collaboration-runtime/src/native_message_dispatch.rs:475` returns `NativeFailureKind::NoActiveTurn`; the caller sees not submitted, reason `noActiveTurn` (test `explicit_steer_rejects_idle_without_starting_work`, `crates/collaboration-service/tests/integration/message_delivery_paths.rs:163`) |
| What the caller is told on the prompt tool | `ConversationOperationFailureKind` (`crates/collaboration-protocol/src/provider_conversation_contract.rs:795-817`) has `CannotSteer`, which means the opposite case (a turn is running and the agent cannot take input). It has no kind for "no turn is running" |

The evidence helper's trace of every entry is `Question 1` of the inventory at `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-25-harness-part-2/harness-part-2-inventory.md:238`. Read it; it lists the callers and the tests.

## Assignment

Task guidance: **Designed Outcome**. Span: **Cross-domain** (the session machine, the Host's executor and its two entry routes, the ACP runtime's reply handling, the public failure kind, the tests).

## What must be true afterwards

1. **Idle at admission.** An explicit steer to a session with no running turn is refused. No turn starts, nothing is handed to the harness, nothing is saved as dispatched. The input id is free to be sent again as a prompt.
2. **The turn ended first.** An explicit steer accepted while a turn was running, whose turn ends before the harness takes the input, is refused in the same way, in both windows of the table above (before the saved mark returns; after hand-over, when the harness answers that a prompt is required). It never becomes a prompt.
3. **One answer on both surfaces**, with effect "none":
   - the prompt tool with `delivery: steer`: a new kind `ConversationOperationFailureKind::NoActiveTurn`, message exactly `no running turn; send a prompt, or use auto`. Its doc comment says what the caller may do next. (Lead's decision: a new kind, because `CannotSteer` means a turn is running. The name reuses the word the Codex route already shows.)
   - a message delivered with steer through the ACP route: not submitted, reason `noActiveTurn`, the same outcome the Codex-native route gives today. Not `steerUnsupported`, not `localRejection`.
4. **Auto does not change**, in any case: idle → a prompt; running and the agent can steer → a steer; the harness answers "a prompt is required" after hand-over → the same input goes as a prompt (today's `steer_replacement` path, same input id); the turn ends before the saved mark returns → the mark is undone and the input is answered not sent, with no prompt (today's behaviour, see ruling 1).
5. **Notices do not change.** Their table of 19 November stands: a notice for a running session is delivered into its turn; the Host keeps `Refuse` for them.
6. **The machine knows which steer it holds.** At admission the session machine records whether the steer was asked for by name or chosen by auto, in its declared state, and the authorization it issues carries that. The idle policy the Host passes to `HarnessBinding::offer_steer` comes from that record: named or notice → `Refuse`; auto → `AllowOwnerPrompt`. The Host does not work it out again from other facts.
7. A refused explicit steer names the valid moves in its answer and nowhere invents a new state: this is a refusal at admission or a settled "not sent", not a new session state.

## Tests

Five tests assert today's behaviour and change to assert the refusal. The owner's decision is the authority for changing them; say so in each commit message.

- `t2_explicit_steer_on_idle_uses_the_prompt_path_and_preserves_the_input`, `crates/provider-session-machines/src/session_owner/owner_followup_test.rs:547`
- `node_tap_idle_steering_uses_one_normal_prompt`, `crates/acp-client-runtime/tests/integration/typed_extension_node_tap.rs:361` (the ACP client's own behaviour under `AllowOwnerPrompt` may be unchanged; decide from what the test drives, and say which)
- `steering_injects_during_a_prompt_and_starts_a_normal_prompt_when_idle`, `crates/codex-router-host/src/external_provider_runtime/runtime_test.rs:80`
- `an_explicit_steer_starts_a_prompt_when_idle_and_refuses_an_unsupported_active_turn`, `crates/codex-router-host/tests/integration/provider_send_behaviour.rs:656`
- `idle_claude_steer_starts_a_normal_prompt`, `crates/codex-router-host/tests/integration/provider_acp_steering_route.rs:468`

New or extended, each through the real route with the scripted provider the neighbouring tests use:

- explicit steer, idle: the refusal, its kind and exact message, zero frames to the provider, and the same input id then accepted as a prompt;
- explicit steer, the turn ends before the mark returns: refusal; no prompt is written;
- explicit steer, the provider answers "promptRequired": refusal; no replacement prompt is written (the race tests beside `crates/codex-router-host/tests/integration/provider_send_races.rs:484` show how to hold that window);
- auto, the provider answers "promptRequired": still exactly one prompt with the same input id, only after the mark is undone; auto, the turn ends before the mark returns: today's answer, unchanged (ruling 1);
- a message with steer on the ACP route, idle: not submitted, `noActiveTurn`;
- a notice: unchanged, by its existing tests with assertions untouched;
- the machine's transition and model tests cover the new record in both directions of the table;
- the published schema test of `collaboration-mcp` (`published_schema_matches_the_rust_types`) passes after the new kind is blessed.

**Wrong builds that must fail these:** `admit_steer` starting a prompt when idle; the Host passing `AllowOwnerPrompt` for a named steer; an idle auto input refused; the refusal answered as `CannotSteer`.

## Ending checks

- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` and `cargo nextest run` for `provider-session-machines`, `switchboard-harness-contracts`, `acp-client-runtime`, `codex-router-host` (its unit tests **and its whole integration target**), `collaboration-protocol`, `collaboration-contracts`, `collaboration-runtime`, `collaboration-service`, `collaboration-mcp`, `collaboration-client`; the architecture check and the cycle ratchet. Counts and exit codes in the hand-back. Every crate that uses a changed type is in this list on purpose; add any the compiler shows.
- Hosted checks run on Linux only. Name any test your host cannot run; the Lead runs those.
- **No new build folder**: build only in your worktree's normal `target/`; no `CARGO_TARGET_DIR`; wrong builds are applied in place and restored; nothing is run from `target/` unsigned.
- No file over 1,000 lines. No source-scan test. No wall-clock waits. No Python. No change to stored data or to a wire format between the Router and a harness. The repository is public.
- **Version 0.1.164**: `Cargo.toml`, `cargo update --workspace --offline`, the schema snapshot (`BLESS_PROVIDER_OBSERVATION_SCHEMA=1 cargo nextest run -p collaboration-mcp published_schema_matches_the_rust_types`), and a line in `RELEASE_NOTES.md` a user can act on. If main has moved to 0.1.164 by then, take the next number.

## Stop and return to the Lead when

- any path other than a named steer reaches `admit_steer`'s idle branch;
- the change needs a new column, a new saved value, or a changed signature on a trait of `switchboard-harness-contracts`;
- a notice test's assertion would have to change;
- an existing test outside the five above would have to change its assertion.

## Rulings of 25 November, 22:07 EST (the Implementer's stop and the Verifier's challenge; they win over the text above)

1. **Auto when the turn ends before the saved mark returns.** Today the mark is undone and the input is answered not sent; no prompt is written (`input_effects.rs:839-867` and `:396-405`, read by the Lead). That stays. The plan's first version said auto became a prompt in that window too; that was wrong about today's code, and D48 changes nothing for auto. The Lead reports the difference between auto's two windows to the owner as a finding; it is not built here.
2. **Two more tests assert the replacement after "a prompt is required":** `crates/codex-router-host/src/external_provider_supervisor/tests/steer_work_receipt_test.rs:253-338` and `crates/provider-session-machines/src/session_owner/owner_ports_test.rs:697-759`. Change their input from a named steer to auto and keep their assertions; add beside each a named-steer case that asserts the refusal and no replacement.
3. **"Named" is set where the caller's choice is known**, and nowhere else: `PromptBusyPolicy::Send(MessageDelivery::Steer)` and `DeliveryAdmission::Requested(MessageDelivery::Steer)`. It is never inferred from the shape of the command. `provider_acp_busy_prompt.rs:78-107` uses an exact-turn steer for auto and keeps its own fallback; it stays auto.
4. **A harness that answers "started a new turn"** did start one. That is reported as it is, for a named steer as for auto, and never rewritten as a refusal.
5. **The stale-turn check after the mark and before hand-over** (`dispatch_effects.rs:250`, and the ACP transport's own): a named steer whose turn ended there gets the same refusal. If the code there cannot tell "the turn ended" from "the run was replaced", report that before changing it. A replaced run stays "stale generation".
6. A steer to a **running** turn whose agent cannot take input is answered exactly as today on every surface: `CannotSteer` at the owner and at the ACP delivery admission, and `UnsupportedCapability` with its guidance from the prompt tool, which remaps it (`provider_owner_prompt.rs:303-309`; asserted by `provider_send_behaviour.rs:722-730`). The first wording of this ruling named only the first; nothing here changes (22:26 EST).
7. The ACP message route has two places that can hide the reason as a generic "not submitted": the admission error and the settled unsent answer (`provider_acp_delivery_route.rs:462-496`). Both carry `noActiveTurn`; each gets its own wrong build.
8. Proof is taken at the caller: through the prompt tool's protocol result and through the real ACP message route. A private reducer reason or the Codex-native stand-in does not count for the ACP route.
9. **Build folders.** Neither worktree had a built `target/debug`; the Lead's earlier "warm" was wrong. At 22:06 the Lead put a copy-on-write clone of the one fully built folder into `target/debug` of both worktrees. Cargo reuses its third-party crates and their build scripts from it. Third-party crates recompiling is cargo's business and never a reason to stop (the Lead withdrew two stop rules on 25 November).

10. **(22:11 EST; corrects ruling 5.)** The refusal "no running turn" is given only when **no turn is running** at the moment the Router finds the steer's turn gone. When the steer's turn ended and **another turn is already running on the same run**, today's answer stands for a named steer as for auto: not sent, reason "turn ended". "No running turn" would be false there. So `t2_existing_turn_take_rejects_a_target_when_b_replaces_a_on_the_same_run` (`owner_followup_test.rs:180-245`) keeps its input and every assertion; do not change it. Add one named-steer case where the turn ended and nothing is running at that check: it gets the refusal, and no prompt is written.

## The independent code review at `ab0c5c12a`, 23:17 EST: not ready, six findings, all accepted

The review is `../../../evidence/2026-11-25-reading-and-checks/review-d48-code.md`. Read it whole. The Lead checked finding 1 in the code (`router_session_app_server_methods.rs:513-547`, `provider_acp_session_route.rs:695-729`, `provider_session_command_port.rs:326-387` on main).

11. **Two more callers ask for a steer by name, and one of them still sends a prompt in the caller's place** (finding 1; must fix; widens ruling 3, which listed two sites). The provider-backed app-server listener's `turn/steer` (the caller names the exact turn) and the ACP frontend's `_session/steering` both reach `HostSessionCommandPort::steer`, which goes on as an exact-turn steer marked auto. So when the turn ends at hand-over the Router undoes the mark and queues a prompt, and the app-server method has a second fallback of its own: on "prompt required" it calls `commands.prompt` itself. Under D48 both callers are named steers:
    - the steer command carries who asked: named for `turn/steer` and `_session/steering`; auto for the busy-prompt helper (`provider_acp_busy_prompt.rs:78-107`), which keeps its own fallback. The command port does not guess from the command's shape;
    - a named one whose turn has ended sends nothing in its place, by any layer: the reducer queues no replacement, and the app-server method's own call to `commands.prompt` goes;
    - each frontend answers in its own protocol's words for "there is no running turn to steer". The ACP frontend already has them (the failure "No running turn to steer" when idle; the outcome `promptRequired` afterwards) and keeps them. For the app-server method, use the error that protocol already gives for a steer that names a turn which is not running; if it has none that is truthful, stop and tell the Lead;
    - name each existing test of these two frontends whose assertion changes, before changing it; D48 is the authority. Add the caller-route proof for each: the turn ends at hand-over, the caller gets the refusal, no prompt frame is written.
12. **The model tests must generate steers** (finding 2; must fix). The property test's generator never introduces a named steer, an auto input while running, or a notice steer, so the new pending record is never exercised by a generated schedule. Add them, with an outcome check that fails if the origin is dropped or the wrong input is advanced across mark, turn end, undo and a late completion.
13. **The replaced-run answer and the real pre-take fence get tests** (finding 3). Hold a named steer across a change of generation and show the public `StaleGeneration` with effect none, with the old reason's projection kept as a control. Drive the real hand-over fence after a marked turn ends, through the ACP transport, and show no frame left for the provider. Add the wrong build "the new reason mapped back to unavailable".
14. **The idle refusal is shown to save nothing as dispatched** (finding 4). On the real caller path, read the operation's saved dispatch field, or a store witness that the mark path was never invoked. Add the wrong build "a mark saved before the refusal".
15. **Restore the one assertion that was strengthened** (finding 5): `auto_queued_during_restore_steers_when_the_first_prompt_takes_wire` keeps its old condition (the pattern ignores the new field); the origin gets its own new test.
16. **The new prompt API test fails at its boundary instead of spinning** (finding 6): wait on the foreground's start or the fixture's completion, so a refused foreground fails there. Correct the Cursor test's comment that still says an idle steer prompts.
17. **Two files are at the limit**: `acp-client-runtime/src/test_support/acp_owner_fixture.rs` is at 1,000 lines and `owner_reducer/input_effects.rs` at 997. Split each by responsibility before adding to it; say how in your entries.

## After this piece

Part two of the harness contract branches from main after this merges; both touch the session executor.

## The reviewer's recheck at `57ba2189d`, 26 November, 23:57 EST: not ready; one must-fix, two receipts owed

Report: `evidence/2026-11-25-reading-and-checks/review-d48-code-recheck.md`. Findings 2, 5 and 6 closed. Findings 3 and 4 closed in the positive proof; each still owes its wrong-build receipt at this head. The amendment changed no caller-visible answer for any method other than a named steer; the test-only hold cannot reach a released Host. I read the blocking finding in source (`steer_effects.rs:38`) and accept it.

18. **A named steer whose turn ends before the owner admits it gets the named answer** (must fix). `admit_existing_steer` answers `GenerationChanged` whenever the session's turn is not the exact running turn named, for every origin. Between the command port's first turn sample and that admission the Host awaits the route claim, two reads and the supervisor reservation. Named, same generation, idle: the D48 refusal. Named, same generation, another turn running: the expected/actual mismatch. Named, generation replaced: stale generation. Auto and Notice: as on main, with a control. Proof needs a hold after the first sample and before owner admission. Decided in the reducer from the origin; no second classifier in the frontends.

Also in this round, from my own read of `2aee7169e`: the shared native error mapping had been changed for every method; it is now local to `turn/steer` (`57ba2189d`). I had the baseline wrong: `turn/interrupt` never used that mapping; main answers -32000 "provider session unavailable", and the test asserts those bytes.

**Ruling 18 narrowed, 00:00 EST.** The Implementer showed, and I confirmed (`owner_reducer.rs:168–176`, `steer_effects.rs:25–36`), that a named exact-turn steer already enters `admit_steer`, whose idle guard answers "no active turn". The reviewer's same-generation idle case is therefore already right; I had accepted it after reading only `admit_existing_steer`. The idle case stays in the proof as a control. The defects are the other two: another turn running on the same run, and a replaced generation.

## The reviewer's second recheck at `ae61c919d`, 26 November, 00:19 EST: not ready; one item

Findings 3 and 4 closed with their wrong-build receipts. The same-owner admission cases closed. The reviewer withdrew its idle claim. Auto, Notice and non-steer callers unchanged. I confirmed the remaining item in source (`provider_owner_delivery.rs:227`, `:242` compare incarnation and generation for the queue plan; a new owner's machine starts at `UNTRACKED`).

19. **A named steer's sample carries the whole run identity** (must fix; last round). The sample drops the owner's incarnation; a replacement owner's first run repeats the old owner's generation number, so a request sampled on the old owner is answered "no active turn" or the mismatch on the new one, where stale generation is required. Carry and check incarnation and generation where the supervisor opens the owner for admission; a control in which the number repeats across incarnations; wrong build: the incarnation ignored.

## Ruling 19 closed; the reviewer's third recheck at `f43c16479`, 26 November, 00:31 EST: ready

The named sample carries the transport run (incarnation and generation), read from the same owner snapshot as the turn; the supervisor compares it with the owner handle it selected for admission and answers the retained stale-generation refusal before any mailbox submission. Proof: a real failed-owner recovery in which the generation number repeats, idle and holding another turn, both frontends; the tenth wrong build (the incarnation ignored) fails the caller's assertion. Verifier: 12 passed at `f43c16479`. The merge waits for the Implementer's ending checks and the hosted checks.

**Merged**, 26 November, 00:57 EST: PR 447 squash-merged as `1d0fd6d2ddbcba8d880210788b65ef8d3b4d1997`, version 0.1.164, after the reviewer's third recheck (ready), the Verifier's observation at `f43c16479` and green hosted checks. Nothing released. One hosted shard failed once on a test outside this change (a native `turn/start` right after a turn's completion notice answered "busy"); it reproduced once in 300 local runs on this head, D48 touches nothing on that path, and the Verifier is writing the record of the ordering gap for a later fix. Debt: `provider_session_command_port.rs` is 965 lines. Part two must port the two test-only holds when it takes main.
