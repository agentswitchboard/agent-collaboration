Verdict: The 1,800 alternating repeats produced no Busy failure on either revision. The source-confirmed completion-to-admission ordering gap remains, but the samples do not distinguish a D48 timing regression from a pre-existing race. The exact producer of the original Busy remains unattributed.

## Scope and source

Main 31875b31c76a49a8982256ec2c4192d326178cb2 and PR #447 f43c164790742f9b59a0d91e9d0eb73b1cd817f0. No product or test edits. Lead commission: 01a21666-6717-7f31-9f44-f23905f530ba. The affected caller is a client of the Router's provider-backed native app-server listener that sends another ordinary turn/start as soon as it sees a correlated turn/completed. A request can encounter Busy due to the just-completed operation even when it is the only new requester.

The unchanged integration test provider_native_skills::native_selected_refusal_is_correlated_before_any_send_and_valid_input_keeps_exact_wire_content waits for the exact previously accepted turn ID at provider_native_skills.rs:245–254, then sends the remove-skill turn at :262–276. It waits for a genuine turn terminal. That signal does not currently imply that the foreground operation stopped blocking independent prompt admission.

The owner reduces SessionCellEvent::TurnEnded and constructs the publish effect (input_effects.rs:674–696 on main, :683–705 on the feature). SessionOwnerMachine::handle commits self.state before returning its outbox (session_owner.rs:697 main, :716 feature). SessionOwnerTask invokes handle and then executes the outbox (session_owner_task.rs:308–322, unchanged); the actual owner reduction cannot follow this turn/completed. The same task executes its publication effect before refreshing the externally read owner watch snapshot (:337–363). The effect offers a Hub inbox batch without waiting for the batch receipt (session_owner_publication.rs:35–59). The Hub's separate worker publishes the event, then app_server_event_forwarding.rs:12–26 renders the notification and router_session_app_server.rs:354–384 sends it. No snapshot barrier joins those two tasks. The externally observed Idle watch can therefore lag the terminal notification even though the reducer has already ended the turn.

Ordinary native turn/start uses commands.prompt with RefuseBusy and PromptAdmission::Direct on both pins. A Running watch with a matching foreground classifies as RefuseWhileRunning, which exempts that same old holder (provider_owner_prompt.rs:80–98; provider_admission_policy.rs:125–130). The owner task cannot reduce a newly queued mailbox command before finishing its current outbox. Thus stale watch by itself is insufficient to explain this exact Busy response. The stronger source mechanism is the order after Idle: admission classifies Independent while the completed operation can still be a same-target outstanding holder. Turn-ended publication and terminal store/caller settlement are separate outbox effects (input_effects.rs and store_effects.rs:9–48); Host admission can refuse against an earlier live holder (provider_operation_index.rs:296–330,359–375,441–451; provider_operation_admission.rs:268–279). Existing native projection flattens different Busy producers to the same -32600 response. A stress failure confirms the symptom rather than proving the particular producer in that occurrence.

The smallest correct ordering is per matching turn and operation. Once the owner knows the prior turn ended successfully, the immediate following turn/start must not make its eligibility decision until that prior operation's relevant dispatch blocker clears. This can be enforced by waiting at admission for that correlated completion or publishing the terminal notification after eligibility is visible. Keep unrelated blockers and genuinely unresolved outcomes intact. Moving only the watch update earlier does not close the custody window.

No existing hold was found for the precise notification-to-Idle-watch interval. ACP BeforePublication gates the ordered writer before a request is taken (acp_transport.rs:492–510), so it cannot force a terminal event. The existing terminal-write hold is library-fixture apparatus without an existing native skills probe that uses it. Using it for this wire scenario would require a test change, so the chosen proof is the authorized exact-test stress comparison.

## Reproduction

Each pin uses the clean verifier worktree, normal target, repository signing runner, CARGO_BUILD_JOBS=4, --test-threads 4, one exact integration selector, no retries, --stress-count 300 and --no-fail-fast. Commands and pins are in the raw logs.

- Feature: 299 passed, 1 failed out of 300, exit 100. Iteration 287 reproduced the hosted remove-skill reply, operation RPC ID 8, code -32600 and message provider session is busy. Raw native-skills-feature-stress.log:1200–1214 and final summary.
- Main: 300 passed, 0 failed out of 300, exit 0. Raw native-skills-main-stress.log. The no-failure sample on main does not disprove the ordering allowed by the unchanged source.

## Busy producer and held controls

Both existing controls passed on each pin (2 passed, exit 0 apiece, native-skills-{main,feature}-hold-controls.log).

- a_marked_create_refuses_an_independent_direct_prompt holds a marked earlier operation and observes the same RefuseBusy direct-prompt admission class for an idle session. At admission_race_test.rs:61–73,104–112 it asserts Validation/Busy/None, the exact “an earlier send is still in flight” text containing the held operation ID, and absence of a new operation row. The fixture holder is a binding-wide create, so this proves the reservation producer under a controlled blocker, not its participation in the native skills failure.
- owner_reply_unsaved_leaves_its_accepted_terminal_writer_in_custody holds a real prompt's terminal write (prompt_custody_test.rs:94–154). It observes the applied outcome and a MayHaveDispatched row while writer custody remains live, then verifies the settled row and custody release upon releasing that write. This proves custody can remain held after an observed prompt outcome. It does not send a fresh native start while held.

There is no matching existing hold in the native test, nor a diagnostic log at the reservation rejection or native formatter that prints the Busy producer. provider_operation_admission.rs:268–279 constructs the discriminating Validation failure and earlier operation text without emitting it as a log. router_session_app_server_methods.rs:593 and native_request_dispatch.rs:282–327 flatten Busy to the wire error. The local failure log captures the same flattened wire error as the hosted report. The exact failing instance is therefore unattributed under the read-only grant. A later causal test should hold the first prompt's terminal writer after the correlated hub event, submit the same next native turn/start, and inspect the internal correlated failure stage/holder before the formatter and after releasing the writer. Do not use the already-Running watch as the causal hold for that test.

## Caller guarantee and proposed ordering cost

A matching turn/completed reports the previous turn's terminal outcome. The native client can inspect its status, but it has no guarantee from this event that the owning operation has released dispatch custody. The current skills helper only matches method and turn ID; it does not assert a successful status or wait for separate admission readiness. It is using the only completion signal in this flow, so replacing the event wait with a delay or fresh history read would not impose the missing ordering.

Prefer a bounded admission wait on the exact predecessor whose turn successfully ended while it still blocks the same session. Use the existing eligibility wake to recheck the blocker before reserving. The required order is the predecessor falling out of the dispatch-blocker predicate before the immediate next independent start is classified as eligible. The native terminal event may remain responsive if admission enforces that ordering. This adds terminal-store/receipt latency to a follow-up only when it races, plus one correlated eligibility check and wake. Preserve the admission deadline and existing refusals for unresolved or different operations. Delaying the terminal notification until the same eligibility condition is visible is another way to impose the order, but adds the storage latency to every terminal notification and requires a bounded policy if terminal persistence fails.

The clean Verifier worktree was returned to f43c16479 after the main comparison. No product or test file was edited.

The Lead reported PR #447 merged as 1d0fd6d2ddbcba8d880210788b65ef8d3b4d1997 (0.1.164), with 11 hosted checks green on rerun, in push 01a2166e-066a-7e21-ae57-9657653539fb. Remote main matched. Compared the owner task, turn-end reducer, hub publication, native translation, prompt classification, admission policy/index and operation settlement files to f43c16479. They are byte-identical at merged main. Repetition counts retain their original pins.

## Alternating extension

Lead commission 01a2166f-4704-7ee1-a85c-8f368090d797. Ran three alternating 300-test pairs (pre-D48, merged) using the same exact selector, signing runner, nofile 65536, four Cargo jobs, four nextest threads, no retries, and no fail-fast. Every additional batch completed all 300 iterations and exited 0. No CLI, test, fixture, runner or nextest configuration changes were made. The tested fixture, runner and nextest configuration are byte-identical across the comparison revisions.

| Sample | Revision | Passed | Failed | Exit |
|---|---|---:|---:|---:|
| Original pre-D48 | 31875b31c | 300 | 0 | 0 |
| Original feature | f43c16479 | 299 | 1 | 100 |
| Alternating extension, pre-D48 | 31875b31c | 900 | 0 | 0 per batch |
| Alternating extension, merged | 1d0fd6d2d | 900 | 0 | 0 per batch |

All six extension logs sit beside this record as native-skills-{pre-d48,merged}-batch-{1,2,3}-stress.log. Total pre-D48 sample: 1,200 passed, no failures. Combined feature/merged observations: 1,199 passed, one exact Busy across the two explicit pins. That one was in the original feature sample; none recurred on merged main. Neither of the Lead's occurrence criteria was met. The pre-D48 symptom is still unobserved at runtime, and the merged pin supplied no repeat of the feature failure. Restored the clean original Verifier checkout at f43c16479 after the run.
